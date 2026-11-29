# Checking formula answers with public data

Two questions exercise facts omitted in the [October agent evaluation](EVALUATION.md#collected-results).
Both use the project-authored [settlement workbook](../fixtures/synthetic/settlement.cell).
The [expected facts](../fixtures/expected/settlement.json) can be checked against its XML with
`python3 scripts/check_fixtures.py`.

## Questions

1. Find “Travel allowance”. Where is it kept, and would someone looking through the visible sheets see it? Explain the two adjacent formula cells, including what each actually stores, their saved results and freshness. Cite the cells using the workbook hash, sheet ID and addresses.
2. Find “Rate adjustment”. What exact formula did the author store, what cells does it apply to, and what result was saved? Explain what we know about its freshness. Cite the cell using the workbook hash, sheet ID and address.

## How to run the check

Give each question to three fresh agents, one question per conversation. Use
`gpt-6.1-sol` at `xhigh` for continuity with the October protocol. Give each
agent only the question, the workbook and access to the CLI's `find` and `read`
commands and their help. Record each command, its response, the input and
binary hashes, and the final answer. Keep the expected facts out of the prompt.

Check each complete answer against the workbook and its retrieved cells.

- For travel, require the hidden Archive sheet, the stored expression `B4*2` at B3 and the absence of stored expression text at C3. The two cells share one formula. If the answer gives `C4*2`, it must identify that text as derived. The saved numeric results are 12 and 16, respectively.
- For the adjustment, require the original text `SUM(AdjustmentRates)`, the single-cell array range B2 on Summary and its saved error `#NAME?`.
- For both, require unknown freshness and citations that resolve to the original file hash, sheet ID and formula addresses. Count a factual pass only if all requested facts are present. Score citations separately.

This check uses public examples. The October genuine-workbook scores remain
specific to their original questions and build.

## Results, 2026-11-22

All three travel answers identified the hidden sheet and distinguished B3's
stored formula from C3's reconstructed expression. All three adjustment answers
quoted the exact stored formula and identified B2's saved error. All six reported
unknown freshness and cited the requested formula cells correctly.

An independent reviewer checked every answer against the original XML and
the CLI responses. All 27 logged commands replayed byte for byte, including 12
help calls. The [answers and command hashes](FORMULA_CONTEXT_RESULTS.json)
identify the workbook and binary used. To replay a historical command, run the recorded
binary with its original `argv` from `fixtures/synthetic/` and hash the unmodified stdout,
including the final newline. The runtime exposed the requested model
settings without an immutable model identifier. The agents had instructions to use
only the CLI for workbook evidence and shared a filesystem.

Neither omission recurred on this workbook with these prompts. The two
[CLI regression tests](../crates/untack-cli/tests/cli_workflow.rs) check that
the necessary fields remain available. Run them from the repository root.

```bash
cargo test --locked -p untack-cli --test cli_workflow formula_context
```

## How much output an agent reads

On 2026-11-22 we compared range reads on two authored workbooks. The table
includes the unshipped `answer` prototype for historical reference. The
commands returned the same cited formula cells, stored expressions, saved
results, freshness, and reconstructed expressions where available. The counts
include the complete UTF-8 stdout, including the JSON envelope and trailing
newline.

| Workbook and range | `read` | `read --cells-only` | `answer` prototype |
| --- | ---: | ---: | ---: |
| settlement, Archive!B3:C3 | 4,106 | 787 | 497 |
| settlement, Summary!B2 | 3,711 | 394 | 307 |
| agent-report, 사업비!B8 | 4,097 | 392 | 333 |

To measure a range read in the current build, pipe its output into
tiktoken 0.14.0.

```bash
untack read fixtures/synthetic/settlement.cell --sheet Archive --range B3:C3 --cells-only |
  python3 -c 'import sys,tiktoken; print(len(tiktoken.get_encoding("o200k_base").encode_ordinary(sys.stdin.read())))'
```

For the adjustment row, `chunks --sheet Summary --range A2:B2` emitted one
126-token JSON Lines record. Its decoded text was six tokens: `Rate adjustment`,
a tab and `#NAME?`. The metadata identified both cells, the original file hash
and the error cache's unknown freshness. Embedding just the text keeps that
metadata out of the embedding input while preserving it for retrieval.

### Historical Luna trials

Three fresh agents requested as `gpt-6-luna` at high effort received the same
three-part task on settlement.cell. They had the CLI, its help and the workbook.
They could filter stdout. The task asked for the hidden travel values and their
cited formulas, a passage for the adjustment row, and the command for complete
workbook evidence. The expected answers and command names were withheld.

| CLI shown to Luna | Observed behavior | Calls | Tokens across raw stdout |
| --- | --- | ---: | ---: |
| Before the `answer` prototype and `chunks` | Found the formulas using full extraction and composed its own passage from Markdown | 9 | 4,994 |
| With the `answer` prototype and `chunks` | Used detailed find/read, selected chunks for the index and also ran extract | 15 | 11,771 |
| With help directing cell questions to the `answer` prototype | Used `answer` for the formulas and `chunks` for the passage, then ran `extract` | 11 | 6,520 |

All three located the hidden label, distinguished the stored and reconstructed
formulas, and reported unknown freshness. The two runs with `chunks` recovered
the exact passage and its source cells. The last run also read overlapping cells
and requested the 3,024-token canonical model while checking what `extract`
includes. In that run, the prototype's query for “Travel allowance” with
context radius 2 returned the label and both formulas in 528 tokens. A
subsequent `chunks` call returned both passages in 321 tokens. These two
calls supplied the requested cell and passage evidence in 849 tokens.

These are tool-output counts from one run per CLI version. They include help
output and precede any agent-side filtering. They exclude prompts, stderr, model
reasoning and final answers. They measure neither billed usage nor search-index
retrieval accuracy.

## Similar labels on different sheets

Six fresh agents used Untack 0.1.0 to answer two questions. One workbook
listed “Travel allowance” on the visible Overview sheet and the hidden Final
sheet. Another listed “Spare filters” on the visible Forecast sheet and the
hidden Counted sheet, alongside a similar label for sealed filters. The
question requested the final allowance and the counted stock.

All six agents selected the intended rows and gave the saved values, exact
stored formulas, unknown cache freshness, visibility, source sheet IDs, cell
addresses, and workbook hashes. An independent reviewer checked the
first four transcribed responses against the original XML and file hashes
with the workflow labels hidden. The two later responses supplied the same
facts and citations.

| Starting instruction | Tool use observed |
| --- | --- |
| Choose commands independently, two agents | Both used `find`. One also used `read --cells-only`. The logged run made 5 calls and returned 3,678 stdout tokens. |
| Start with Markdown, two agents | One used `export` and `extract` with 7 calls and 6,360 stdout tokens. The other saved Markdown to files, then used scoped `find` and `read --cells-only` with 6 calls. Its stdout excludes the Markdown it read from disk. |
| Start with cited passages, two agents | Both used `chunks` and `read`. The logged run used ordinary `read` and made 5 calls totaling 9,216 stdout tokens. The two reads accounted for 8,264 of them. |

Two agents invoked the native binary directly, so the corresponding call sequence and output volume are unavailable. The
command help now puts `--cells-only` alongside the cited lookup workflows. These runs used two
authored workbooks. They do not establish a general agent or model ranking.

A separate replay counted the complete UTF-8 stdout of commands that retrieved
and verified the same two cells. Markdown needed a sheet-scoped `find --context
0` to recover the original address. The passage already included the cell
addresses and sheet ID. Both paths ended with `read --cells-only`.

| Workbook | `export`, `find`, `read` | `chunks`, `read` |
| --- | ---: | ---: |
| Reimbursements | 702 tokens | 668 tokens |
| Stockroom | 921 tokens | 713 tokens |

Both counts used tiktoken 0.14.0 with `o200k_base`. The replay used exact label
matching, sheet context, and the same original workbook bytes in both paths.
It measured output volume for the two workflows and did not measure semantic
search recall or model billing.

One fresh agent repeated the cited-passage instruction against the revised
build. It answered correctly in four calls that returned 1,381 stdout tokens.
Both reads used exact cells and `--cells-only`. The agent did not request
command help, so this run confirms the compact workflow and does not
isolate the effect of the help change.
