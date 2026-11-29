# Full corpus recheck after refactoring — 2026-10-20

All **1,266 previously readable valid workbook paths still pass** against the
refactored release. The complete historical corpus of **1,314 paths / 1,305
unique original hashes** was checked, including expected rejections and locked
inputs. This follow-up extends the smaller corpus checks in the
[refactor validation](REFACTOR_VALIDATION_20261020.md).

| Category | Result |
| --- | --- |
| Open without a password | 1,259 / 1,259 passed |
| Known-password inputs | 7 / 7 passed |
| Previously readable valid paths | 1,266 / 1,266 passed |
| Valid inputs with unavailable passwords | Same 2 remain locked |
| Known corrupt inputs | Same 41 remain rejected |
| Prohibited DTD fixtures | Same 4 remain rejected |
| Non-workbook ODF style fragment | Same 1 remains rejected |
| Acceptance changes | 0 |
| Complete sheet-inventory JSON changes | 0 |
| Original input/source-hash mismatches | 0 |

The two unavailable-password paths remain `prior-xls/51832.xls` and
`prior-xlsx/calamine/pass_protected.xlsx`. They were not counted as passes in
this run or in the historical readable denominator.

## Method and evidence

The manifest and previous outcomes are the frozen inputs/results of
Each original path's
SHA256 was verified before and after processing. Identical original bytes reuse
the same extraction result, matching the historical harness's deduplication
policy; every manifest path remains represented in the results.

The exact release CLI runs `sheets` with ordinary limits and an explicit password
file only for the seven known cases. Acceptance requires exit 0 or 2, the complete
bounded sheet response and the original input hash. This command performs
canonical extraction. Complete inventory JSON, including sheet identities,
visibility, bounds, counts and coverage summaries, matches the historical
responses for every accepted case. This is an acceptance/inventory regression
check, not equality of every field in a full canonical model, native rendering
or formula recalculation. Partial models still count as accepted.

Temporary password files from the original campaign had expired. Six credentials
were recovered from upstream test/default-implementation sources. The seventh
was verified against the original BIFF5 XOR key and verifier using the documented
Office default; independent decryption also matched the historical plaintext
SHA256. The seventh is recorded as verified inference, not an explicit upstream
password annotation. Credentials remain in private files, with local recovery
scripts and public-source snapshots retained for subsequent runs.

The [result manifest](FULL_CORPUS_REFACTOR_VALIDATION_20261020.json) pins the tested
commit, current/historical executable hashes, input manifest, complete local
results and harness hashes. Detailed records and credential-source evidence are
under ignored `data/full-corpus-refactor-20261020/`. Historical reports and their
original results were not overwritten. No production-code changes were needed.
