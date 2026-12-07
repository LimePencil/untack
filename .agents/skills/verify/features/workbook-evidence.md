# Discover sheets and cite workbook evidence

Find a label, read the cells next to it, and verify the exact source of the saved result. Use sheet inventory or workbook metadata when you need more context.

## Sub-features

- `inventory` lists sheet IDs and visibility and can omit hidden sheets.
- `cite` finds a label and reads the saved formula values beside it.
- `formula-caches` lists saved formula results by cache state.
- `audit` compares query metadata with the canonical workbook model.

## How to get to it (user POV)

- Run `sheets FILE` when the sheet name or ID is unknown.
- Run `find FILE --query TEXT` when the address is unknown. Run `read FILE --sheet-id ID --range A1 --cells-only` to cite a known address.
- Run `formula-caches FILE --state missing` to find formula cells without a saved result.
- Run `inspect FILE` for paged metadata. Run `extract FILE` for the canonical model.

## Driving it with the command logger

Preconditions. Doctor passes and the bundled `fixtures/synthetic/settlement.cell` is present. [Authored fixture expectations](../../../../fixtures/expected/settlement.json)

```bash
book=fixtures/synthetic/settlement.cell
drive evidence-sheets 0 sheets "$book"
drive evidence-visible-sheets 0 sheets "$book" --exclude-hidden
drive evidence-sheets-page-1 2 sheets "$book" --page-size 1
sheet_token=$(python3 -c 'import json, sys; print(json.load(sys.stdin)["continuation"])' \
    < "$verify_dir/evidence-sheets-page-1.stdout")
drive evidence-sheets-page-2 0 sheets "$book" --page-size 1 --continuation "$sheet_token"
python3 - "$verify_dir" <<'PY'
import json
from pathlib import Path
import sys

run = Path(sys.argv[1])
full, first, last = (
    json.loads((run / f"evidence-sheets{suffix}.stdout").read_bytes())
    for suffix in ("", "-page-1", "-page-2")
)
assert first["start_index"] == 0 and last["start_index"] == 1
assert first["sheets"] + last["sheets"] == full["sheets"]
assert first["file_hash"] == last["file_hash"] == full["file_hash"]
assert first["total_items"] == last["total_items"] == len(full["sheets"])
assert last["continuation"] is None
PY
drive evidence-find 0 find "$book" --query 'Travel allowance' --context 0
drive evidence-visible-find 0 find "$book" --query 'Travel allowance' --context 0 --exclude-hidden
citation=$(python3 - "$verify_dir/evidence-find.stdout" <<'PY'
import json
import sys

with open(sys.argv[1], encoding="utf-8") as stream:
    match, = json.load(stream)["items"]
source = match["source"]
assert match["data"]["sheet_name"] == "Archive"
assert source["range"] == "A3"
print(source["sheet_id"], source["file_hash"])
PY
)
read -r sheet_id workbook_hash <<< "$citation"
drive evidence-read 0 read "$book" --sheet-id "$sheet_id" --range B3:C3 \
    --cells-only --expected-file-hash "$workbook_hash"
drive evidence-inspect 0 inspect "$book" --preview-cells 0
drive evidence-extract 0 extract "$book" --format json
```

- The full inventory lists visible `Summary` (`sheet:1`) then hidden `Archive` (`sheet:2`). The filtered inventory lists `Summary` and the filtered search returns `items: []`.
- The two inventory pages reconstruct the full `sheets` array in order.
- The read reports hidden `sheet:2`. The two citations point to `B3` and `C3` with the same hash as the match. B3 stores `B4*2` and the saved value `12`. C3 has empty stored formula text, a derived expression `C4*2`, and the saved value `16`. Both caches report unknown freshness.
- The `workbook` item in `inspect` reports two sheets and one hidden sheet. Match its `source.file_hash` to the top-level `source.sha256` in `extract`. The canonical model includes both sheets in inventory order.

### Check cache state and citations

Use the public cell-semantics fixture. Its extraction status is partial, and
the requested cache lists are complete.

```bash
book=fixtures/synthetic/cell-semantics.cell
drive formula-caches-missing 2 formula-caches "$book" --state missing
drive formula-caches-empty 2 formula-caches "$book" --state empty
drive formula-caches-error 2 formula-caches "$book" --state error
```

- The missing result cites B1 on `sheet:1` and has a null typed value.
- The empty results cite B2 and B8. B2 has a typed empty string. B8 has a null typed value.
- The saved error cites B4 and has a typed value of `#DIV/0!`. The same spelling in ordinary cells yields no cache item.
- Each citation's `file_hash` equals the SHA-256 of the original fixture. Each cache reports `freshness: "unknown"`.

## Gotchas

- `--cells-only` returns cell items with coverage and `read_scope`. Use plain `read` when the proof also needs workbook or sheet metadata items such as names or merges.
- Follow `sheets --page-size` or `inspect` continuations until the token is null. Keep the workbook and the options that select records the same.
- The fixture uses OOXML in a `.cell` file. For native Cell8 behavior, choose a matching fixture from the [HanCell fixture catalog](../../../../fixtures/hancell/README.md).
