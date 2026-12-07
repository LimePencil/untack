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
