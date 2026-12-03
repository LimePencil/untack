# Export Markdown and range views

Read a worksheet as Markdown, find a tentative table range, and render a selected range as HTML with citations.

## Sub-features

- `markdown` prints or saves a document for all sheets, including hidden sheets, or for one selected sheet.
- `table` suggests a table range and renders an explicit selection in Markdown or HTML.
- `view` renders the selected range as HTML with saved formula results and expandable formula evidence.

## How to get to it (user POV)

- Run `export FILE` for Markdown. Add `--sheet` to select a sheet and `--output` to write a document.
- Run `tables FILE` for suggestions and `read-table FILE --sheet-id ID --range RANGE` to read a specific range. Add `--format html --output PATH` to save the view.
- Run `view FILE --sheet-id ID --range RANGE` for an HTML range view. Add `--output` to write a standalone document.

## Driving it with the command logger

Preconditions. Doctor passes and `fixtures/synthetic/settlement.cell` and `fixtures/synthetic/agent-tables.cell` are present. [Authored table expectations](../../../../fixtures/expected/agent-tables.json)

```bash
book=fixtures/synthetic/settlement.cell
drive doc-all-sheets 0 export "$book"
drive doc-markdown 0 export "$book" --sheet Summary
drive doc-save-markdown 0 export "$book" --sheet Summary --output "$verify_dir/outputs/summary.md"
cmp "$verify_dir/doc-markdown.stdout" "$verify_dir/outputs/summary.md"

book=fixtures/synthetic/agent-tables.cell
drive doc-tables 0 tables "$book" --sheet '표문맥'
drive doc-table 0 read-table "$book" --sheet-id sheet:1 --range A1:C5
drive doc-save-table 0 read-table "$book" --sheet-id sheet:1 --range A1:C5 \
    --format html --output "$verify_dir/outputs/table.html"
drive doc-view 0 view "$book" --sheet-id sheet:1 --range A1:C5 \
    --output "$verify_dir/outputs/view.html"
```

- The workbook export includes `Summary` and hidden `Archive` in that order. The selected-sheet export includes `Rate adjustment` and the saved error `#NAME?`. The save receipt's byte count equals the size of `summary.md`.
- The table suggestions include `A1:C5` on `sheet:1`. The `read-table` envelope cites that range and its Markdown contains `항목` and `금액`. The saved HTML files contain the same header text and a merge spanning the three columns. Check each HTML receipt's byte count and `source.file_hash`. The `view` receipt reports `formula_view: "saved_values"`.

## Gotchas

- A table suggestion is tentative. Use an explicit range for the rendered document. Include each intersecting merge in full for HTML.
- `read-table` and `view` return JSON on stdout. Use `--output` to write a standalone HTML document.
- Exit `2` can come with `saved: true` when the workbook is only partially extracted. Open the output and check the receipt before deciding whether the requested range was usable.
