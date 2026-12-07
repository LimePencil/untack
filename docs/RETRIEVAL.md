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
The other adds the sheet name to the passage `text`. Both include hidden
sheets and use BM25 with normalized words and Korean syllable bigrams. The
ranker receives the question text. The expected workbook, sheet, and cells
go to the scorer only.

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
