# Workbook retrieval evaluation

Untack's `chunks` command exports passage text with the workbook hash, sheet
ID, sheet name, and cell addresses. This evaluation tests whether adding the
sheet name to the indexed text helps a lexical search find the right cells
across several workbooks. See the [CLI indexing workflow](CLI.md#build-a-retrieval-index).

## Reproduce the comparison

Run the evaluation from the repository root with Python 3 and a built Untack CLI.

```bash
cargo build --locked -p untack-cli
mkdir -p data/retrieval
python3 scripts/evaluate_retrieval.py --binary target/debug/untack > data/retrieval/results.json
```

The JSON report includes the executable and manifest hashes, input workbooks,
passage counts, and per-question results. The evaluation uses the
[questions and pinned workbook hashes](../fixtures/retrieval_questions.json).
The nine public workbooks include native HanCell Cell8 and OOXML saves.
The 26 Korean and English questions cover repeated labels, hidden sheets,
named columns, saved formula results, and literal values.
Pass `--manifest PATH` to use another set of pinned workbooks and questions.
The expected answers in the bundled set come from the authored workbook
contents and fixture checks.
See the [HanCell fixture notes](../fixtures/hancell/README.md) and the
[OOXML formula fixtures](FORMULA_CONTEXT.md).

## Scoring

Each comparison indexes the same corpus. One index uses the passage `text`.
The other adds the sheet name to the passage `text`. Pass
`--include-workbook-names` to add a third index that also appends the input
filename stem. Pass `--compare-separate-fields` to include both filename arms.
All indexes include hidden sheets and use normalized words and Korean syllable
bigrams. The ranker receives the question text. The manifest's expected
workbook, sheet, and cells go to the scorer only.

Use `--chunk-bytes N` to set the maximum UTF-8 text bytes per passage across
all indexes. The minimum is 4. The report records an explicit choice as
`chunk_bytes`. The default invocation uses the Untack CLI's passage size.

At rank one or rank five, a question passes if the passages retrieved so far
cite every expected cell in the expected workbook and sheet. A fragment of a
split cell counts toward address coverage because its citation can resolve to
the full cell. Questions can require both a row label and a header when they
establish the meaning of a value.

The evaluation also reads each expected cell with `--sheet-id`,
`--cells-only`, and `--expected-file-hash`. It checks the source address and
the stored value or saved formula result against the expected answer. An
operational or citation failure stops the run. A search miss is recorded as a
ranking result even when the source read succeeds.

These scores describe lexical passage retrieval on this fixed corpus.
Embedding search, cell selection within a passage, and answer generation
would require separate evaluations.

## Results on Untack 0.1.5

Both indexes used 33 passages. Seven inputs returned partial extraction with
usable passages. All 57 expected cell reads returned the pinned source and
value, including the cells that search missed.

| Questions | Text top one | Text top five | Text and sheet name top one | Text and sheet name top five |
| --- | ---: | ---: | ---: | ---: |
| All 26 | 17 | 23 | 26 | 26 |
| English, 14 | 10 | 13 | 14 | 14 |
| Korean, 12 | 7 | 10 | 12 | 12 |

The text-only index missed all three questions about the Local Data, Linked
Report, and Renamed value 한글 sheets. Those passages contain the requested
values, but the question terms that identify the sheets appear only in the
sheet names. Sheet names also moved the intended Quality tag passages above
similarly labeled passages from other sheets. All nine improved questions
named the target sheet.

## Workbook names on parallel saves

The [workbook-name questions](../fixtures/retrieval_workbook_name_questions.json)
pin eight existing HanCell saves. Each question names a workbook in English
or Korean. The saves within each group share a sheet name, cell addresses,
and saved answers. Each file has its own hash. A passage from another save
can contain the same answer. The citation must match the requested file hash.

Run the comparison with Untack 0.1.6 and its default passage size.

```bash
mkdir -p data/retrieval
python3 scripts/evaluate_retrieval.py --binary target/debug/untack \
  --manifest fixtures/retrieval_workbook_name_questions.json \
  --include-workbook-names > data/retrieval/workbook-names.json
```

All three indexes used 13 passages. The evaluation verified all 14 expected
cell reads. The workbook name improved rank one relative to sheet names alone
on three questions and moved one Linked Report question from rank one to rank
two.

| Questions | Text top one | Text top five | Text and sheet name top one | Text and sheet name top five | Text, sheet name, and workbook name top one | Text, sheet name, and workbook name top five |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| All 8 | 1 | 5 | 2 | 8 | 4 | 8 |
| English, 4 | 1 | 4 | 1 | 4 | 2 | 4 |
| Korean, 4 | 0 | 1 | 1 | 4 | 2 | 4 |

This small comparison measures retrieval for questions that explicitly name
one of several similar workbooks.

## Separate field lengths

The `separate_fields` arm uses BM25F with passage text, sheet name, and
filename stem as three equally weighted fields. It normalizes each term
frequency against its field's average length across passages with `b = 0.75`.
It sums those frequencies before applying BM25 saturation with `k1 = 1.2`.
Document frequency counts the passage once whenever any field contains the
term.

Set `UNTACK_016` to the executable from the published Untack 0.1.6 archive.
Run the comparison at each of the tested passage sizes.

```bash
mkdir -p data/retrieval
for chunk_bytes in 2048 512 128; do
  python3 scripts/evaluate_retrieval.py --binary "$UNTACK_016" \
    --manifest fixtures/retrieval_workbook_name_questions.json \
    --compare-separate-fields --chunk-bytes "$chunk_bytes" \
    > "data/retrieval/workbook-name-fields-$chunk_bytes.json"
done
```

The evaluation verified all 14 expected cell reads for the eight workbook-name
questions at each passage size.

| Passage bytes | Concatenated top one | Separate fields top one | Concatenated top five | Separate fields top five |
| ---: | ---: | ---: | ---: | ---: |
| 2,048 | 4 | 8 | 8 | 8 |
| 512 | 4 | 8 | 8 | 8 |
| 128 | 3 | 5 | 6 | 8 |

On the 26 default-manifest questions, the two filename arms returned the same
rank for every question at all three sizes. Both ranked 26 questions first at
2,048 bytes, 25 at 512 bytes, and 23 at 128 bytes. Both reached all 26 answers
within five passages at each size. These results cover the two pinned
manifests.

## Held-out workbook names and format aliases

The [held-out manifest](../fixtures/retrieval_workbook_name_holdout.json)
pins seven authored saves with paths and SHA-256 hashes disjoint from both
earlier manifests. CSV import and Timing each have Cell8, OOXML, and BIFF8
versions with the same saved evidence. Ledger contributes its OOXML save
and a different row from the questions on the native save. The native
ledger overlaps the default manifest, so the held-out corpus has no
parallel ledger save.

Each file has one question that uses its exact filename and one that uses
a format alias such as HanCell Cell8, Office Open XML, or Excel 97–2003.
Each pair keeps the language, sheet, and target cells fixed. Three
additional controls omit the workbook cue and designate the OOXML save
for scoring. The CSV import and Timing controls are ambiguous across
parallel saves by design. The questions, file order, target cells, and
groups were fixed before ranking. Report the two cue groups separately
from the controls.

The targets are the Ledger row at B5, C5, and E5, the CSV import row at
A2:C2, and the Timing row at A10, C10, and D10. The OOXML values come from
the worksheet XML and its shared strings. The binary values come from
the independent [Workbook stream oracle](../scripts/legacy_record_oracle.py)
and agree with the equivalent OOXML records. The two formula targets use
saved results from the source records. See the
[HanCell fixture notes](../fixtures/hancell/README.md).

Run all the same ranking arms on the released Untack 0.1.6 executable.
Keep the ranker parameters, equal field weights, and corpus fixed across
the three passage sizes.

```bash
mkdir -p data/retrieval
for chunk_bytes in 2048 512 128; do
  python3 scripts/evaluate_retrieval.py --binary "$UNTACK_016" \
    --manifest fixtures/retrieval_workbook_name_holdout.json \
    --compare-separate-fields --chunk-bytes "$chunk_bytes" \
    > "data/retrieval/workbook-name-holdout-$chunk_bytes.json"
done
```

### Held-out results

The two filename arms returned the same rank on every held-out question
at all three sizes. Exact filenames raised top-one coverage relative to
sheet names alone at each size. On format-alias queries, the filename arms
tied sheet names alone at 2,048 and 512 bytes and returned one fewer
top-one answer at 128 bytes.

The runs used the release binary with SHA-256
`b30c4fa4fad533706376c1d988a872a1307982a3b47ed8b8bcdb0b6de6a59dee`.
The three caps produced 9, 12, and 35 passages, respectively. All seven
workbooks reported partial extraction with usable evidence. All 51 target
cell reads passed at each cap. Each score below gives the top-one and
top-five counts.

| Passage bytes | Questions | Text | Text + sheet | Concatenated filename | BM25F |
| ---: | --- | ---: | ---: | ---: | ---: |
| 2,048 | All 17 | 7 / 17 | 7 / 17 | 11 / 17 | 11 / 17 |
| 2,048 | Exact filename, 7 | 3 / 7 | 3 / 7 | 7 / 7 | 7 / 7 |
| 2,048 | Format alias, 7 | 3 / 7 | 3 / 7 | 3 / 7 | 3 / 7 |
| 2,048 | No-file control, 3 | 1 / 3 | 1 / 3 | 1 / 3 | 1 / 3 |
| 512 | All 17 | 7 / 17 | 7 / 17 | 11 / 17 | 11 / 17 |
| 512 | Exact filename, 7 | 3 / 7 | 3 / 7 | 7 / 7 | 7 / 7 |
| 512 | Format alias, 7 | 3 / 7 | 3 / 7 | 3 / 7 | 3 / 7 |
| 512 | No-file control, 3 | 1 / 3 | 1 / 3 | 1 / 3 | 1 / 3 |
| 128 | All 17 | 2 / 12 | 5 / 12 | 4 / 13 | 4 / 13 |
| 128 | Exact filename, 7 | 1 / 5 | 2 / 5 | 3 / 6 | 3 / 6 |
| 128 | Format alias, 7 | 1 / 5 | 2 / 5 | 1 / 5 | 1 / 5 |
| 128 | No-file control, 3 | 0 / 2 | 1 / 2 | 0 / 2 | 0 / 2 |

Per-question ranks appear in the same arm order as the score table.

| Question | 2,048 bytes | 512 bytes | 128 bytes |
| --- | --- | --- | --- |
| `csv-import-biff8-filename` | 1/1/1/1 | 1/1/1/1 | 1/1/1/1 |
| `csv-import-biff8-format` | 1/1/1/1 | 1/1/1/1 | 1/1/1/1 |
| `csv-import-native-filename` | 2/2/1/1 | 2/2/1/1 | 2/2/1/1 |
| `csv-import-native-format` | 2/2/2/2 | 2/2/2/2 | 2/2/2/2 |
| `csv-import-ooxml-filename` | 3/3/1/1 | 3/3/1/1 | 3/3/1/1 |
| `csv-import-ooxml-format` | 3/3/3/3 | 3/3/3/3 | 3/3/3/3 |
| `ledger-ooxml-filename` | 1/1/1/1 | 1/1/1/1 | 2/1/2/2 |
| `ledger-ooxml-format` | 1/1/1/1 | 1/1/1/1 | 2/1/2/2 |
| `timings-biff8-filename` | 1/1/1/1 | 1/1/1/1 | 4/4/4/4 |
| `timings-biff8-format` | 1/1/1/1 | 1/1/1/1 | 4/4/4/4 |
| `timings-native-filename` | 2/2/1/1 | 2/2/1/1 | 17/17/9/9 |
| `timings-native-format` | 2/2/2/2 | 2/2/2/2 | 18/18/17/17 |
| `timings-ooxml-filename` | 3/3/1/1 | 3/3/1/1 | 6/6/4/4 |
| `timings-ooxml-format` | 3/3/3/3 | 3/3/3/3 | 6/6/6/6 |
| `csv-import-ooxml-no-file` | 3/3/3/3 | 3/3/3/3 | 3/3/3/3 |
| `ledger-ooxml-no-file` | 1/1/1/1 | 1/1/1/1 | 2/1/2/2 |
| `timings-ooxml-no-file` | 3/3/3/3 | 3/3/3/3 | 6/6/6/6 |

The 17 questions share targets within each fixture family. The rankers
match lexical tokens, and ties follow the corpus order. This comparison
covers the three authored families and the selected file and format cues.
