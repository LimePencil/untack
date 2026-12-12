# Build a cited retrieval index

Generate JSON Lines passages with source addresses and verify a retrieved value against its original cell. Use a continuation when the index must be built in bounded pages.

## Sub-features

- `stream` emits one cited passage per JSON line and can save the stream to a file.
- `recover` uses a passage's source to read an exact cell.
- `resume` reassembles the same records from pages.
- `context` adds readable labels without moving citations, including in CSV and TSV files.

## How to get to it (user POV)

- Run `chunks FILE` for stdout or add `--output PATH` for a saved index.
- Run `chunks FILE --page-size N` for a page envelope. Pass the returned token with `--continuation` to resume.
- Use `read FILE --sheet-id ID --range A1 --cells-only --expected-file-hash HASH` to verify a retrieved cell.

## Driving it with the command logger

Preconditions. Doctor passes and `fixtures/synthetic/settlement.cell` is present. [Retrieval reference](../../../../docs/CLI.md#build-a-retrieval-index)

```bash
book=fixtures/synthetic/settlement.cell
drive chunks-stream 0 chunks "$book"
drive chunks-save 0 chunks "$book" --output "$verify_dir/outputs/settlement.jsonl"
cmp "$verify_dir/chunks-stream.stdout" "$verify_dir/outputs/settlement.jsonl"
reference=$(python3 - "$verify_dir/chunks-stream.stdout" <<'PY'
import json
import sys

with open(sys.argv[1], encoding="utf-8") as stream:
    passage = next(row for row in map(json.loads, stream) if row["sheet_name"] == "Summary")
cell = next(cell for cell in passage["cells"] if cell.get("value_kind") == "error")
start, end = cell["text_bytes"]
assert passage["text"].encode("utf-8")[start:end] == b"#NAME?"
print(passage["sheet_id"], cell["address"], passage["file_hash"])
PY
)
read -r sheet_id address workbook_hash <<< "$reference"
drive chunks-read 0 read "$book" --sheet-id "$sheet_id" --range "$address" \
    --cells-only --expected-file-hash "$workbook_hash"
drive chunks-first 2 chunks "$book" --page-size 1
token=$(python3 -c 'import json, sys; print(json.load(sys.stdin)["continuation"])' \
    < "$verify_dir/chunks-first.stdout")
drive chunks-last 0 chunks "$book" --page-size 1 --continuation "$token"
```

- The stream starts with `Rate adjustment` and `#NAME?`. Check the receipt's byte count against the saved index. The read cites `Summary!B2`, returns the same saved error, and repeats the workbook hash in the passage.
- The first page has complete extraction, `response_status: "truncated"`, and a continuation. The last page has `response_status: "complete"` and a null continuation. Concatenate both `records` arrays and compare the result with the parsed stream in order.

## Check delimited passages

```bash
drive chunks-csv 0 chunks fixtures/retrieval/expenses.csv --input-format csv --with-context --chunk-bytes 128
drive chunks-tsv 0 chunks fixtures/retrieval/inventory.tsv --input-format tsv --with-context --chunk-bytes 128
drive chunks-tsv-window 0 chunks fixtures/retrieval/inventory.tsv --input-format tsv --with-context --sheet-id tsv:1 --range A2:E2
```

- In `csv:1`, verify that `A2` cites `00047` and `D2` includes the line break inside the quoted field. Later passages can include `first row` in `context_text`.
- In `tsv:1`, the tab in `E2` is part of the value. The range beginning at row 2 must omit first-row hints.

## Gotchas

- `--output` and pagination are separate entry points. Use the same workbook bytes, build, and selection when resuming.
- Interpret `text_bytes` as offsets in decoded UTF-8 text. Slice the encoded text to verify a cited span.
- The default includes hidden sheets. Verify `--exclude-hidden` separately when the index must omit them.
