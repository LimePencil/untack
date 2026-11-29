# Fixtures and independently checked evidence

The additional [HanCell NEO acquisition manifest](../fixtures/neo_originals.json)
pins 115 new original workbooks, including 15 native files with saved version
`9.6.1.0.1`. These originals remain under
ignored `data/`; they are not part of the distributed synthetic fixtures below.

The [synthetic manifest](../fixtures/synthetic/manifest.json) lists the project-authored public inputs. They are OOXML examples, malformed packages, and a non-workbook marker created by a Python standard-library generator; none was produced or opened by HanCell. The metadata catalog also pins **seven genuine original HanCell workbooks**, whose bytes remain under ignored `data/` because redistribution is not cleared.

The original baselines were `sadari`, `random-name-picker`, and `2048`. Four further representative inputs also include `2048`. The seventh distinct input is a saved `#DIV/0!` sample. [genuine_manifest.json](../fixtures/genuine_manifest.json) retains original SHA256, source URLs/pages, retrieval times, embedded producer strings, archive membership where applicable, and redistribution notes. Public download access is not a redistribution license. No exact HanCell release is inferred from the generic producer string `Cell/12.0300`.

## Reproduce without third-party Python dependencies

```bash
python3 scripts/generate_fixtures.py --check
python3 scripts/check_fixtures.py
```

The first command regenerates fixtures in a temporary directory and checks complete ZIP bytes against the tracked copies. Fixed member order, timestamps, permissions, and `ZIP_STORED` avoid compression-library variation. To intentionally regenerate after editing author inputs, run `python3 scripts/generate_fixtures.py`, review hashes and expectations, then run the checks again.

With the retained original corpus present:

```bash
python3 scripts/check_fixtures.py --require-genuine
python3 scripts/measure_fixtures.py --output data/fixture-measurements
```

`--genuine` checks available originals and lists unavailable files as not run. `--require-genuine` fails if a selected input is unavailable. The measurement script reads the corpus manifest, hashes every original, and streams cell and shared-string XML. The command above writes fresh copies of `genuine_manifest.json` and `measurements.json` under `data/fixture-measurements`. The tracked [measurements.json](../fixtures/measurements.json) records the original batch. To use another retained corpus path, pass `--corpus PATH`.

Each file has author-written expected JSON under [fixtures/expected](../fixtures/expected). The checker independently compares original XML element presence/text/attributes, relationships, styles, and source hashes. Each run reports the inputs and facts it verified. A historical run covered 526 facts across the 14 synthetic and seven genuine inputs then available. The Rust suite checks the parser output. The [agent evaluation](AGENT_TASKS.md) scores answers and citations. Historical SheetJS/openpyxl results are comparison evidence, never the sole oracle.

## Genuine representative identities

| ID | Original filename / embedded producer | SHA256 / direct XML evidence |
| --- | --- | --- |
| sadari | `sadari.cell`; `Cell/12.0300` | `983cd9b1479bbf31577a3ef1132657a63c129b8441662b9cb5d96c26b86d102c`; Sheet1 B2 `사다리타기`, D5/D6 `10/20`, VBA part present. |
| random-name-picker | `Random-Name-Picker.cell`; `Cell/12.0300` | `542caa9a46b94a34f78f9cbf2522b43dfa12dc0e1b9a25188af5f39eadd27da0`; Sheet1 B3/C3/D3 original formulas and saved `8/2/6`. |
| 2048 | `2048.cell`; `Hancom Office Hcell 2014 VP/0900.0100.01` | `d1f772447c259665bbc45f8ed0ee1e82f0e60de7661deeaed7ab8a16fa73e34d`; five original sheet names, six unnamed cell styles, VBS part present. |
| heritage-date | `우리나라 문화유산_완성.cell`; `Cell/12.0300` | `01f95dd4c12bd0eb8c892b99b84178661cf8c561ff827014c5ad3038896fb7ac`; E5 serial 17760/style 8/format 14 in both branches; E7 saved 24903/formula E6-E5. |
| government-contract | `2026 계약제교원 발령관리 자동화프로그램(초중고통합_20260420버전).cell`; `Cell/12.0300` | `14e61d5db091195d7c17ec94db0f4bd8347014461d33842a2d72ff69480f3d74`; present-empty B10 string cache, shared AA2:AB3 anchor/follower, typed saved errors, cellStyles declared 5/actual 1. |
| government-field-trip | `4. 학교장허가 교외체험학습 자동화서식.cell`; `Cell/12.0300` | `3e91685e427633ff51ba369722031a38ec27a9306153e9cad080a3cbf746ea84`; 기초자료 F2 array formula/ref F2:F2/saved `#NAME?`. Source restriction against externally distributing modified/re-edited forms is retained in the manifest. |
| olympic-errors | `올림픽분석-대한민국 강세 종목.cell`; `Cell/12.0300` | `cdc9f478dcf4876f29a02db6d800c97718ad3f7fc5e4c3cdb38a820287265a56`; T16 formula `S16/SUM($S$16:$S$30)` and saved typed `#DIV/0!`. |

Originals live at `data/corpus/files/<SHA256>.cell`. Obtain retained bytes through the recorded source or archive when permitted, then verify the pinned hash; changed downloads do not satisfy the old oracle. The local source archive contains 174 original packages, but the seven selected files alone are not representative of every HanCell generation or real-world workbook.

## Public synthetic coverage

| Input | Independently authored cases |
| --- | --- |
| `agent-report.cell` | Korean text, merged title anchor, currency/percent/duration/leading-zero formats, saved total, hidden row/column/sheets, scoped defined names, hyperlink relationships, comment author/text, recoverable long Unicode cell text. |
| `agent-tables.cell` | Adjacent tables, repeated headers, blank separator, subtotals/grand totals, hidden detail row, conflicting unit text, merged titles and nearby note. |
| `cell-semantics.cell` | Absent/explicit blank/empty string/zero, boolean, missing/present-empty/present caches, shared index zero versus absent, shared/array formula metadata, seven standard errors plus unknown error, rich shared/inline strings, 1900 serials 0/59/60/61/17760. |
| [settlement.cell](../fixtures/synthetic/settlement.cell) | Hidden shared-formula master and follower, single-cell array formula and its saved error. Used by the [formula answer checks](FORMULA_CONTEXT.md). |
| `date1904.cell` | Explicit `date1904="true"`, serials 0/1/0.5/60; author-known calendar interpretations remain independent of host timezone. |
| `hancell-styles.cell` | Record-level AlternateContent inside style collections. The XML checker verifies the saved branches, unnamed style and differential formats. The release check verifies four effective cell formats, their number-format IDs, the cellXfs count diagnostic and the schema 2 omission of differential formats. |
| `sparse-bounds.cell` | A1 and XFD1048576 despite declared A1; another sheet declaring the entire grid with only B2 present. Three explicit cells, no dense rectangle. |
| `unsupported-features.cell` | Hidden sheet with extracted value plus independently inventoried VBA/VBS/drawing/chart/external-link parts; binary payloads are inert synthetic markers. |
| `missing-worksheet.cell`, `malformed-xml.cell`, `duplicate-part.cell`, `unsafe-relationship.cell` | Missing referenced part, unclosed XML, ambiguous duplicate ZIP name, target escaping package root. Fail explicitly. |
| `limit-entries.cell`, `limit-text.cell` | Small fixtures triggering caller-supplied entry/string budgets: 27 entries with maximum 16; 24,576-byte string with maximum 1,024. |
| `non-ooxml.cell` | Non-ZIP author marker produces unsupported detection; this is not evidence of decoding a genuine legacy generation. |

Shared-string count attributes deliberately disagree with actual records in `cell-semantics`; actual nodes establish the string index. Serial 60 in the 1900 system is the fictitious leap day and must not silently become a real Gregorian date. A formula's present-empty `<v>` is preserved as storage evidence even where its intent is ambiguous. Saved-result freshness remains unknown.

## Measured limits and initial budgets

The 174 retained original files total 40,030,595 compressed bytes. These maxima were measured from original bytes on 2026-10-15:

| Measurement per original workbook | Maximum |
| --- | ---: |
| Compressed input | 5,932,536 bytes |
| Expanded ZIP data | 49,151,936 bytes |
| Largest XML part | 11,618,358 bytes |
| ZIP members / sheets | 45 / 29 |
| Explicit cell records | 2,121,306 |
| Actual shared-string records | 50,943 |
| Shared-string XML / decoded UTF-8 | 2,578,353 / 1,354,841 bytes |
| Largest single decoded string | 2,480 UTF-8 bytes |

The genuine government-contract fixture alone has 414,731 explicit cell records, 11,744,203 expanded bytes, and a 6,994,585-byte worksheet. These include formatted stubs; used rectangle area is not a valid proxy for actual cells. Shared-string byte totals count unique strings, rather than multiplying them by references. [measurements.json](../fixtures/measurements.json) pins each maximum's original hash and every representative's detailed metrics.

Concrete initial defaults were coordinated with the schema and resource enforcement implementation:

| Budget | Initial default |
| --- | ---: |
| Input / total expanded / one ZIP part / one XML part | 64 / 256 / 64 / 32 MiB |
| ZIP members / sheets / explicit cells | 4,096 / 256 / 3,000,000 |
| Shared strings / decoded shared-string bytes | 1,000,000 / 64 MiB |
| One decoded string / aggregate decoded model text | 8 / 128 MiB |
| XML depth / nodes per part / retained XML bytes | 128 / 2,000,000 / 64 MiB |
| Processing time | 30,000 ms, cooperatively checked |
| Output bytes / response items | 8 MiB / 1,000 |
| Label preview / recoverable content chunk | 256 / 65,536 Unicode scalar values |

These budgets include observed corpus headroom and bound work, not peak resident memory. The time budget is cooperative rather than an operating-system process deadline. Response truncation and parser resource failure have separate statuses; text chunks and continuation hashes make response-only omissions recoverable. Use [Limits](../crates/untack-core/src/limits.rs) for authoritative field names/defaults and [the schema](SCHEMA.md) for their response semantics. The fixture limit overrides use those exact serialized field names.

## Public binary controls and additional table labels

The [HanCell-authored ledger fixtures](../fixtures/hancell/README.md) cover
the same project-authored workbook saved by HanCell as native Cell8 and
OOXML. The public CLI tests check the saved cells, source citations,
visibility, rendering, picture metadata, and session responses.

The [HanCell-authored fixtures](../fixtures/hancell/README.md#repeated-formula-groups) include two
Cell8 workbooks that exercise array and data-table membership at repeated
cells within and beyond their saved group ranges.

`fixtures/legacy/manifest.json` pins three project-authored CFB examples, generated without downloaded document bytes by `scripts/generate_followup_fixtures.py`. `cargo test` exercises their public extraction/export paths. `--check` reproduces them exactly. Existing synthetic and genuine manifests retain their historical identities.

`fixtures/table_holdout.json` freezes eight regions and exhaustive selected-sheet header labels from six further original workbooks before the first discovery run. Its original test result and subsequent adapted result are separate: after inspecting misses, this sample is a regression set, not an untouched holdout for the new rules. `scripts/measure_table_holdout.py` measures whole-sheet header precision/recall, closest candidate rectangle intersection-over-union, supported-cell inclusion and extra cells. Labels come from original XML, not parser output; boundaries deliberately exclude surrounding titles/URLs. The corpus is purposively selected and does not estimate accuracy for all HanCell files.

`fixtures/acquisition.json` makes source URLs, original/archived hashes and member names available for the pinned modern, legacy and additional table inputs. `scripts/acquire_fixtures.py` checks local identities or explicitly downloads one selected original. See [setup and remaining private dependencies](DEVELOPMENT.md).

[youngjin_2020.json](../fixtures/youngjin_2020.json) pins 73 additional publisher
originals: 72 readable OOXML packages and one encrypted wrapper. They have
independent saved-cell and Markdown checks. These files are private local prerequisites,
not redistributed fixtures or evidence for new legacy-binary support.

[youngjin_neo.json](../fixtures/youngjin_neo.json) pins 54 additional publisher
OOXML originals and one distinct non-workbook share-metadata file. Its three
archive member names remain available without inflating the workbook count.
They have independent saved-cell/export checks.
Original contents remain under ignored `data/`.

[education_2014.json](../fixtures/education_2014.json) pins 15 OOXML teaching
originals selected through two nested ZIP layers. Each `archive_chain` layer
records its source hash and exact member name; `download_referer` records the
public linking page required by this host. These are not new native-binary witnesses.
