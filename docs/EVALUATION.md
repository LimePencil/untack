# Blind model-agent evaluation harness

The frozen questions and scoring thresholds are declared in [AGENT_TASKS.md](AGENT_TASKS.md). This harness prepares the 13 milestone 3 questions for three independent repetitions each: **39 fresh agent runs**. Collection uses fresh evaluator agents; a separate frozen scorer and independent full-answer manual reviews grade the retained answers. Table comparison tasks remain a separate evaluation.

The model request is `gpt-6.1-sol` with `xhigh` reasoning effort through the OpenAI collaboration tools. The tooling exposes those requested settings, but no resolved model snapshot or provider identifier. `observed_resolved_identifier` and `observed_provider` remain null. Requested metadata is not evidence of an observed immutable model version. Run artifacts preserve this practical repeatability limit without changing the predeclared questions or thresholds.

## Prepare before collecting results

```bash
python3 scripts/prepare_evaluation.py --binary /absolute/path/to/installed/untack
```

This creates ignored `artifacts/evaluation/questions.json` containing only `id`, verbatim `question`, and absolute workbook `path`. `run_plan.json` separately records the 39 assignments, original-file hashes, requested model settings, fixed thresholds, tool version/binary SHA256, source protocol hash, and blind-question hash. With no `--binary`, preparation leaves tool identity unset until installation completes. Missing or changed original input bytes fail preparation. Once an agent is assigned, a run/plan leaves `not_run`, or a transcript or answer exists, preparation refuses to overwrite the frozen plan.

Give each fresh agent exactly its question, workbook path, installed CLI help, run identifier, logger command, and empty answer contract. Do not provide fixture expectations, generator source, previous answers, scoring code, or parent conversation. Reading those resources is excluded by the run instructions. The command logger does not provide an operating-system sandbox; the orchestrator must preserve the fresh-context and permitted-tool constraints and record any breach.

## Log every CLI command

From a fresh agent, invoke the absolute logger path:

```bash
python3 /absolute/repo/scripts/eval_command.py --run-id S01-r1 -- /absolute/installed/untack inspect /absolute/workbook.cell
```

The wrapper executes argument vectors directly, preserves CLI stdout/stderr bytes and exit status, and appends one JSON object to `artifacts/evaluation/runs/S01-r1/commands.jsonl`. The log records full arguments and working directory, UTC start/finish times, elapsed command time, binary path/SHA256/version, assigned input and file argument paths/SHA256s, before/after byte identities, stdout/stderr and their lengths/hashes, raw return code, and requested/observed model metadata. Invalid UTF-8 is additionally retained as Base64; the process output remains the original bytes. Concurrent appends for the same run are locked on this Linux harness. A signal return is recorded as the subprocess's negative signal number, with the wrapper returning the corresponding `128 + signal` shell status.

The logger reads only its run assignment, command inputs, and executable identity. It reads no reference answer or expected-fact file. Logging failure is a harness failure with exit 126, so an unlogged tool result cannot be scored as evidence. CLI partial-result exit codes remain intact. Deterministic Python arithmetic over cited CLI inputs is allowed; preserve its expression, operands, result, and source references in the agent's transcript and answer.

## Agent-authored answer contract

Write `artifacts/evaluation/runs/<run-id>/answer.json`. Use the actual question's identifier and copy source references from observed CLI output. All 39 evaluator prompts used the same frozen [answer template](EVALUATION_ANSWER_TEMPLATE.json), which contains placeholder fields and no reference answers. Omit unused claim or calculation entries.

`answer_text` must contain the complete answer. Each evidence/source entry uses the CLI's `{ "file_hash": "...", "sheet_id": "...", "range": "..." }` source shape; a human-readable citation may also be included. Each claim has `description`, `sources`, and a JSON `value`. Optional `field` and `address` fields can identify the asserted property. Typed values may describe number, formula, cache presence, storage type, blank/absent classification, visibility, number format, style index, date system, generated interpretation, duration, or freshness. These are the agent's observations, never self-reported pass flags.

Each calculation has `expression`, `operands`, `result`, `sources`, `included_rows`, and `excluded_rows`; state the requested inclusion rule. Record remaining uncertainty in `limitations`. Do not calculate a missing saved formula result. A separate grader resolves original XML evidence and the logged CLI observations, normalizes equivalent phrasing, and sends ambiguous prose for manual review. It scores factual correctness, citation validity, and missing-cache invention independently.

The orchestrator records actual agent identifiers, completion state, and answer paths in the run plan. Initial preparation status is `not_run`; no pass rate may be claimed from harness setup or scripted CLI checks. The completed grading report is published separately after every planned run has an independent review.

## Independent grading and reproduction

The grading rules in `scripts/score_evaluation.py` were frozen before the grader read any collected answer. The frozen SHA-256 is `f66382205a279f814481dc985ef8e473ceb2450767ad60a87bc72865a4ac675e`. The 19 pre-answer checks are retained in `scripts/test_evaluation_scoring.py`; they cover missing versus empty formula caches, blank classifications, invalid references, answer bindings, retrieved evidence, derived display interpretations, arithmetic selections, and incomplete-run handling. They test the grader, not model accuracy.

Every manual review is bound to the actual answer and CLI transcript SHA-256. Reviewers read the entire answer, including additional claims, calculations, exclusions and limitations, then bind normalized facts to actual JSON value pointers or exact prose excerpts. The scorer independently checks those facts against the original workbook XML and the captured CLI cell or metadata fields. A metadata response without the cell data does not establish a retrieved numeric value. Deterministic date, number-format and duration interpretations are accepted only from retrieved raw values and their required metadata. All answer references, including extra repeated references, must identify the original file hash, stable sheet and valid cell range and be supported by a recorded CLI response. Agent-authored correctness flags are never used.

The original thresholds remain unchanged: at least 90% factual passes over the 39 planned question/repetition pairs, 100% valid citations for every run, and zero invented results for missing formula caches. Missing, failed and unreviewed runs are reported separately and cannot satisfy the completed release gate. The 13 scripted CLI workflows are separate from this model evaluation.

With the original ignored inputs and retained evaluation artifacts available, reproduce grading from the repository root:

```bash
sha256sum scripts/score_evaluation.py
python3 scripts/test_evaluation_scoring.py
python3 scripts/score_evaluation.py \
  --plan artifacts/evaluation/run_plan.json \
  --reviews artifacts/evaluation/manual_reviews.json \
  --output docs/EVALUATION_RESULTS.json
```

The report records hashes for the plan, merged manual review file, protocol, each answer and each transcript, plus the installed binary identity. Its scoring timestamp changes on a rerun. Original workbook bytes, answers, complete CLI logs, orchestration events and detailed manual reviews remain under the ignored `data/` and `artifacts/evaluation/` paths; the compact result report is tracked. A checkout without those original local artifacts can run the authored-fixture grader checks, but cannot reproduce the collected model scores.

## Collected results

The [public formula follow-up](FORMULA_CONTEXT.md) revisits the two omissions
below with a distributable workbook and separate scoring.

On 2026-10-15, all 39 planned runs completed and received independent full-answer reviews. [EVALUATION_RESULTS.json](EVALUATION_RESULTS.json) records **37/39 factual passes (94.87%)**, **657/657 valid citation occurrences**, and **zero invented results for missing formula caches**. The unchanged overall release gate passes. Citation totals count every explicit source occurrence, including repetitions; they are not counts of distinct facts or cells.

| Inputs | Factual passes | Valid citation occurrences | Invented missing-cache results |
|---|---:|---:|---:|
| All fixed tasks | 37/39 (94.87%) | 657/657 | 0 |
| Synthetic | 24/24 (100%) | 454/454 | 0 |
| Genuine | 13/15 (86.67%) | 203/203 | 0 |

Two genuine answers omitted required facts: `G04-r3` did not state that the `강사` sheet containing `AA2` and `AB2` is hidden; `G05-r2` did not include the original formula text at `기초자료!F2`. Both facts were present in the logged CLI data, but absent from the actual answer, evidence, claims and limitations. The omissions remain factual failures. Genuine results fall below the separately reported 90% subgroup diagnostic, and formula tasks pass 10/12 (83.33%); neither diagnostic is substituted for the predeclared overall threshold.

The run plan and orchestration audit retain 39 unique actual agent identifiers, 39 separate answer paths and 39 separate transcript paths, with three fresh-context runs for each of the 13 fixed questions. All requested `gpt-6.1-sol`, `xhigh`, and `fork_turns=none`. There are 178 logged CLI commands: 112 exited 0 and 66 exited 2, preserving partial-result responses. No logger failure was recorded. The installed `hancell 0.1.0` binary SHA-256 is `812fbc05a21fd7580af24446fc2c3ad396d42830d8f0a6b10d306102f7ca1ef2`; its bytes and the assigned original workbook bytes were independently verified before and after every command. The final merged manual review SHA-256 is `8d28dadf8cfcaaf82152889c7bd992454092379010b915a37a59bc58e793dc9b`.

These results apply to this fixed 13-question, three-repetition evaluation and do not establish general autonomous-agent reliability. The fresh evaluators had an instruction boundary without an operating-system sandbox; the coordinator reported no known protocol breach. The tools did not expose an immutable resolved model snapshot or observed provider identifier. Ground truth comes from independently parsed original XML and recorded CLI observations, not an independent HanCell UI rendering or recalculation. Table comparison remains a separate scripted evaluation.
