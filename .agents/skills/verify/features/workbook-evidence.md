# Discover sheets and cite workbook evidence

Find a label, read the cells next to it, and verify the exact source of the saved result. Use sheet inventory or workbook metadata when you need more context.

## Sub-features

- `inventory` lists sheet IDs and visibility and can omit hidden sheets.
- `cite` finds a label and reads the saved formula values beside it.
- `audit` compares query metadata with the canonical workbook model.

## How to get to it (user POV)

- Run `sheets FILE` when the sheet name or ID is unknown.
- Run `find FILE --query TEXT` when the address is unknown. Run `read FILE --sheet-id ID --range A1 --cells-only` to cite a known address.
- Run `inspect FILE` for paged metadata. Run `extract FILE` for the canonical model.

## Driving it with the command logger

Preconditions. Doctor passes and the bundled `fixtures/synthetic/settlement.cell` is present. [Authored fixture expectations](../../../../fixtures/expected/settlement.json)

```bash
book=fixtures/synthetic/settlement.cell
drive evidence-sheets 0 sheets "$book"
drive evidence-visible-sheets 0 sheets "$book" --exclude-hidden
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
- The read reports hidden `sheet:2`. The two citations point to `B3` and `C3` with the same hash as the match. B3 stores `B4*2` and the saved value `12`. C3 has empty stored formula text, a derived expression `C4*2`, and the saved value `16`. Both caches report unknown freshness.
- The `workbook` item in `inspect` reports two sheets and one hidden sheet. Match its `source.file_hash` to the top-level `source.sha256` in `extract`. The canonical model includes both sheets in inventory order.

## Gotchas

- `--cells-only` returns cell items with coverage and `read_scope`. Use plain `read` when the proof also needs workbook or sheet metadata items such as names or merges.
- A complete `sheets` inventory has no cursor. `inspect` can page. For a broader metadata proof, follow its continuation with the same workbook and inspection options until the token is null.
- The fixture uses OOXML in a `.cell` file. For native Cell8 behavior, choose a matching fixture from the [HanCell fixture catalog](../../../../fixtures/hancell/README.md).
