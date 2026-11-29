# Original workbook checks — 2026-10-20

All 14 Gnumeric workbooks passed the saved-value and formula-record checks.
Six source hashes are new to the local corpus.
The other eight source hashes were already in that corpus.

The [input manifest](../fixtures/gap_originals.json) gives the publisher URLs,
commit identifier, and SHA-256 hashes.
The [result record](GENUINE_ORIGINALS_20261020.json) identifies the tested binary
and the check scripts.
The final release rebuild passed the same checks.
The result record keeps both binary hashes and both results.

The original files stay in ignored `data/`.
The checks did not change the original file bytes.

## Checks

The independent xlrd reader checked 8,503 saved values.
It also checked sheet order, visibility, nonblank coordinates, and merges.
The record check compared 3,761 formula records with their original BIFF8 bytes.
It checked cell addresses, saved cache bytes, token bytes, and unknown cache freshness.
Neither check calculated formulas or compared native display output.

An earlier research harness reported five passes and nine failures.
Its narrow record oracle could not check some CONTINUE, LABEL, and padding forms.
Its single-source assertion also rejected valid shared-formula evidence.

All 14 files opened with the CLI.
The later check uses xlrd for saved values and direct source bytes for formula records.
The earlier failure records stay in the local evidence directory.
They are not parser failures or passing checks.

## Repeat the checks

Install the [research dependencies](../scripts/requirements-research.txt) in a local Python environment.
Get the original files from the URLs in the input manifest.
Check their SHA-256 hashes before use.
Run the following command with the release binary:

```sh
python scripts/verify_saved_originals.py \
  --binary target/release/untack \
  --manifest fixtures/gap_originals.json \
  --output data/new-original-check
```

The output directory must not exist.
Local evidence for this report is under `data/gap-originals-20261020/`.

## Limits

These files add evidence for existing BIFF8 support.
They do not verify other HanCell binary generations or unresolved native field meanings.
They do not prove complete feature interpretation.
