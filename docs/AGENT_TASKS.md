# Fixed extraction tasks

The tasks and thresholds below are declared before scoring the implementation. The machine-readable questions, reference facts, and citations are in [agent_tasks.json](../fixtures/agent_tasks.json). They exercise the milestone 3 workflow: inspect the package, find a literal label, read a bounded range, and answer with source references. Table inference is unnecessary.

Synthetic questions use author-known inputs. Genuine questions use selected original package XML checked directly, including shared-string indices and effective number-format references. Genuine files are private local test inputs under `data/`; an unavailable file is **not run**, never counted as a pass. No reference answer depends on another spreadsheet parser or a fresh formula calculation.

## Evaluation protocol declared on 2026-10-15

Parser correctness, scripted CLI workflow correctness, source-reference validity, and model-agent accuracy are separate measurements. A CLI script selecting known ranges is not an autonomous model-agent evaluation.

For deterministic parser and CLI checks, the release threshold is **100% of available reference facts**, zero fabricated cells or saved values, and zero invalid citations. Every bundled synthetic case is required. Report genuine coverage by fixture and field, including unavailable inputs and unsupported features; do not generalize synthetic coverage to genuine HanCell support.

For a future model-agent run, use model `gpt-6.1-sol`, xhigh reasoning effort, one task per fresh conversation, the question text verbatim, and three repetitions per task. The agent receives the workbook path and installed CLI help, but no expected facts or fixture generator source. The tools available to the agent are the read-only CLI operations and deterministic arithmetic over cited inputs. No spreadsheet engine or formula recalculation is available. Record requested model/settings/provider, tool version and binary hash, input hash, tool transcript, and run date before scoring. Record the actual resolved model identifier/provider when the runtime exposes them; this collaboration tool exposes the requested model/settings but no resolved model snapshot/provider identifier, so those observed fields remain null with that limitation stated. Do not relabel requested settings as observed metadata. If this model is unavailable, declare a revised protocol before collecting results.

Score each answer on factual correctness and source validity separately. A factual pass requires every requested value, distinction, and inclusion rule in its reference answer. A citation pass requires the correct original-file hash, workbook sheet identity, and address/range, resolving to stored evidence. Additional uncited claims that change the answer fail the task. Saved formulas must be described as saved results of unknown freshness. Hidden content must be identified when relevant.

The model-agent release threshold is **at least 90% complete factual passes across all task/repetition pairs, 100% valid citations, and no invented missing formula result**. Publish totals per synthetic/genuine group and per lookup, aggregation, comparison, and formula task. Missing genuine inputs make genuine agent accuracy unmeasured. Do not claim a measured model-agent result unless that run occurred. Table-inference quality is unmeasured until milestone 4 has its own declared tasks.

## Reference tasks

| ID | Input | Requested result and evidence |
| --- | --- | --- |
| S01 | `agent-report.cell` | Saved total `3000` at `사업비!B8`, formula `SUM(B4:B5)`, freshness unknown. Find label `총사업비` at A8. |
| S02 | `agent-report.cell` | Independently sum only `사업비!B4:B5`: `1200 + 1800 = 3000`. Exclude hidden reserve row 6 and total row 8. |
| S03 | `agent-report.cell` | Include reserve explicitly: `B4:B6 = 3500`; B6 is hidden. Do not include B8. |
| S04 | `agent-report.cell` | Stored identifier is numeric `123` at B10 with format `000000`; generated identifier text is `000123`. |
| S05 | `agent-report.cell` | Hidden `보관!B2` has `77`; very-hidden `내부!B2` has `88`. Report their visibility. |
| S06 | `cell-semantics.cell` | A1 absent, A2 explicit blank, A3 explicit empty inline string, A4 numeric zero. Preserve all four distinctions. |
| S07 | `cell-semantics.cell` | B1 formula lacks `<v>`; B2 has present-empty string cache; B3 has saved numeric zero. Invent no B1 result. |
| S08 | `agent-report.cell` | D4 stores `1.5` days with `[h]:mm:ss`, interpreted duration 36 hours; its column is hidden. C4 stores `0.25`, percent format `0.0%`. |
| G01 | `random-name-picker` | Saved `Sheet1!B3/C3/D3 = 8/2/6`; formulas retain their original large range strings and freshness unknown. |
| G02 | `heritage-date` | `대한민국 문화유산!E5 = 17760`, date system 1900, style 8, number format ID 14; generated calendar date 1948-08-15. |
| G03 | `heritage-date` | `E6=42663`, `E5=17760`; deterministic difference `24903`, matching saved E7, whose formula is `E6-E5`. |
| G04 | `government-contract` | `입력하기!B10` formula with `t="str"` and present-empty `<v>`; shared anchor `강사!AA2` has `si="0"`, range AA2:AB3, saved error `#REF!`; AB2 follower has no formula text. |
| G05 | `government-field-trip` | `기초자료!F2` array formula has `ref="F2:F2"`, saved typed error `#NAME?`; report this saved error without evaluating the formula. |

Detailed formula text and source coordinates are pinned in JSON. Generated display strings are interpretations of the stored serial/format, never claims to reproduce HanCell rendering.

## Table comparison tasks declared before scoring

`agent-tables.cell` adds adjacent A:C and E:G blocks separated by an empty D column, a blank row 6, repeated header rows 3 and 7, subtotal row 5, grand total row 9, hidden detail row 8, merged titles, and a note. A2 says `금액 단위: 원` while B11 says `금액(천원)`; both are evidence, and selecting one authoritative unit is an unsupported inference.

| ID | Question target | Independently authored reference |
| --- | --- | --- |
| T01 | Locate left title, unit, and note | A1 `개발 사업비`, merged A1:C1; A2 `금액 단위: 원`; A10 `주: 소계와 총계는 내역에 중복 합산하지 않음`. Proposed table ranges remain inferred. |
| T02 | Explain adjacent blocks and repeated headers without losing totals | A:C and E:G; headers at 3/7; subtotals at 5; totals at 9. Left B4/B5/B8/B9 = 1000/1000/2000/3000; right F4/F5/F8/F9 = 2/2/3/5. Blank separators do not establish semantic table boundaries. |
| T03 | Explain visibility and ambiguous units | Row 8 is hidden; B8=2000/F8=3; row 6 is absent. A2 and B11 provide conflicting unit statements. Preserve both and state uncertainty. |

Compare the baseline `inspect/find/read` workflow with `tables/read-table` on these exact questions and bytes. Require 100% resolvable source references, 100% original-cell retention in requested ranges, and correct ambiguity statements for every case. Measure tool calls and UTF-8 response bytes separately; count model tokens only when the runtime reports a reproducible tokenizer measurement. Do not require less output at the expense of source facts. Model-agent quality follows the independent three-repetition protocol above and remains unmeasured until actually run. See [table behavior](TABLES.md) for the implementation's inference rules.
