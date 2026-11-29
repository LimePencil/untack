# Usability review — 2026-10-20

Eleven of the 12 initial tasks passed their required checks. One password task
had an incorrect credential. That task is inconclusive. A different task with
a corrected input and credential passed. Do not count it as a second run of
the initial task.

The [task manifest](../fixtures/usability_gap_tasks.json) defines the initial
tasks. The [result record](USABILITY_GAP_REVIEW_20261020.json) gives the checks,
input hashes, binary hash, and evidence hashes.

## Method

The judge fixed the questions and rubric before the agents started. Three
agents each received four different tasks. They used responses from the copied CLI as task evidence. The judge did not answer the tasks. Each agent kept
its answers, command output, failed attempts, and output files.

The judge checked source XML, direct SHA-256 hashes, and XLS records. The judge
used xlrd 2.0.2 for saved values and sheet names. The judge used olefile 0.47 to
read the original BIFF stream. For the corrected password task, the judge used
msoffcrypto-tool 6.0.0 and then read the decrypted XML in memory.

## Results

| Task area | Result |
| --- | --- |
| Formula caches | The answer gave different results for missing values, empty strings, and zero. |
| Pagination | All 28 stored cell identities matched source XML. Hidden sheets were included. No identity was repeated. |
| Table inference | The answer kept table boundaries tentative. It identified conflicting unit labels, hidden row 8, totals, and notes. |
| Partial export | The 27-byte Markdown file was saved. The answer explained exit code 2 and feature interpretation that is not complete. |
| Source identity | A direct copy had the same source hash and a different input path. |
| Password session | The initial credential failed. The different corrected task returned three sheets and the saved A1 text. Its hash identified the original encrypted file. |
| Six new XLS originals | All six tasks passed. The independent reader confirmed 49 sheet names in order. |

The XLS evidence check compared 132 saved-value occurrences and 40 formula
records from the command logs. These counts include repeated cells. They are
not counts of distinct workbook cells.

The judge also checked seven cited formula expressions. Six matched the
independent decoder exactly. For the other expression, xlrd returned
`CALL_ADDIN("IMREAL",A6)` and the CLI returned `IMREAL(A6)`. The function identity
and argument agree. Neither reader calculated the formula.

The agents reported partial interpretation and unknown cache freshness. The
answers did not treat an unverified feature as absent. One agent first used
`op` in a session request. The CLI identified the required `operation` field.
The corrected request passed. The logs include both attempts.

## Limits and stored evidence

This review used instruction blinding in a shared workspace. It did not use
filesystem isolation. An immutable model identity was not available. Tasks in
each group shared agent context. Each task had one run. These results do not
show accuracy or performance for other tasks.

The independent checks cover sheet names and order, selected saved values,
formula records, and specified XML facts. They do not prove every optional
inventory field or every feature-coverage statement. The review does not test
later changes to the CLI or disk session caching.

Local evidence is under `data/usability-gap-20261020/`. It includes the frozen
protocol, original run plan, supplemental protocol, copied binary, transcripts,
answers, source oracle, and verification scripts. These local files and original
workbooks are not included in the repository. The original run plan was not
changed for the supplemental task. Its logger has a null `task_id`; its distinct
`run_id`, command arguments, and input hashes identify the run.
