# Read saved chart data

Read the values already saved in a worksheet chart and trace them to the
workbook, worksheet, and anchor.

## Sub-features

- `query` lists saved charts and their citations, with a sheet filter and continuation.
- `coverage` shows chart extraction coverage and diagnostics.
- `model` includes charts under their sheets in the canonical workbook.

## How to get to it (user POV)

- Run `charts FILE --sheet-id ID` for one sheet's charts.
- Run `inspect FILE --charts --preview-cells 0` for coverage and `extract FILE --charts` for the canonical model.

## Driving it with the command logger

Preconditions. Doctor passes and the bundled `fixtures/synthetic/settlement.cell`
is present. The helper creates an OOXML workbook in the run's scratch directory.
[Chart command reference](../../../../docs/CLI.md#read-saved-chart-data)

```bash
book="$verify_dir/scratch/saved-chart.xlsx"
.agents/skills/verify/helpers/chart_fixture.py "$book"
drive charts-query 2 charts "$book" --sheet-id sheet:1
drive charts-coverage 2 inspect "$book" --charts --preview-cells 0
drive charts-model 2 extract "$book" --charts

python3 - "$verify_dir" "$book" <<'PY'
import hashlib
import json
from pathlib import Path
import sys

run, workbook = map(Path, sys.argv[1:])
workbook_hash = hashlib.sha256(workbook.read_bytes()).hexdigest()
query = json.loads((run / "charts-query.stdout").read_bytes())
assert query["extraction_status"] == "partial"
assert query["response_status"] == "complete" and query["continuation"] is None
item, = query["items"]
assert item["kind"] == "chart"
assert item["source"] == {"file_hash": workbook_hash, "sheet_id": "sheet:1", "range": "B3:D5"}
chart = item["data"]
assert chart["title"] == "Travel allowance" and chart["source_part"] == "xl/charts/chart1.xml"
series, = chart["series"]
assert series["kind"] == "pie" and series["name"] == "Saved totals"
assert [point["value"] for point in series["categories"]] == ["Q1", "Q2"]
assert [point["value"] for point in series["values"]] == ["12", "16"]

inspection = json.loads((run / "charts-coverage.stdout").read_bytes())
assert inspection["file_hash"] == workbook_hash
coverage, = (item["data"] for item in inspection["items"] if item["data"].get("feature") == "chart_content")
assert coverage["status"] == "extracted"
model = json.loads((run / "charts-model.stdout").read_bytes())
assert model["source"]["sha256"] == workbook_hash
sheet, = (sheet for sheet in model["sheets"] if sheet["id"] == "sheet:1")
assert sheet["charts"] == [chart]
PY
```

## Gotchas

- Expect exit `2` for this fixture because overall extraction is partial.
  The chart query can be complete, and inspection can report `chart_content` as extracted.
- Chart values are saved evidence and can be stale. The recipe checks the saved series.
