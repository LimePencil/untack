# Full-model comparison — 2026-10-20

All 1,266 readable paths have identical complete JSON responses in this check.
The check compares the previous coverage release with the session-password release.
It includes all 1,314 paths from the previous corpus.

| Result | Paths |
| --- | ---: |
| Identical complete models | 1,266 |
| Changed models | 0 |
| Failed comparisons | 0 |
| Locked files with no available password | 2 |
| Rejected inputs | 46 |

The seven files with known passwords are included in the identical models.
The 46 rejected inputs include 41 corrupt files and four DTD fixtures.
The other input is an ODF style fragment.

## Method

The [comparison script](../scripts/compare_full_models.py) calls `extract` for each binary and input.
It compares the SHA256 of each complete JSON response.
It also compares exit status and checks the original source hash.
It checks each input hash before and after both extractions.
It checks both binary hashes at the end.

The script compares all response bytes. It does not remove fields or reorder arrays.
It stores temporary responses on disk to limit Python memory use.
It keeps changed responses for review.
It does not replace an existing results directory.
Two extraction failures do not count as a successful valid-file comparison.

This check uses an 8 GiB output limit and a 300-second process timeout.
Other extraction limits keep their default values.
The larger output limit lets the script return complete models for the largest inputs.
These limits apply only to this check.

The [result manifest](FULL_MODEL_VALIDATION_20261020.json) records the executable, input-manifest, script, and result hashes.
Detailed results are under ignored `data/full-model-gap-20261020/comparison/`.
Password files stay private.

## Limits of this result

Identical models show that this release keeps the previous extracted evidence.
They do not prove that either release interprets all stored features.
The check does not add missing interpretation.
This check does not calculate formulas or check native display.
It does not replace independent comparisons with original records.

## Repeat the check

Use the original files and the binaries identified in the result manifest.
For the historical result, replace `target/release/untack` below with the identified session-password binary.
Supply a private JSON object that maps manifest IDs to password-file paths.
Do not put passwords in this object.
If you omit the object, the script reports password-protected files as locked.

```bash
python3 scripts/compare_full_models.py \
  --baseline data/remaining-coverage-20261019/final-hancell \
  --binary target/release/untack \
  --manifest data/remaining-coverage-20261019/corpus/combined-manifest.json \
  --password-files data/full-model-gap-20261020/password-files.json \
  --output data/full-model-repeat
```
