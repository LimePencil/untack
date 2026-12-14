"""Generate deterministic OOXML inputs and requests for local performance checks."""

import argparse
import json
from pathlib import Path

from generate_fixtures import inline, number, package, row, worksheet, write_zip


def column(index: int) -> str:
    prefix, letter = divmod(index - 1, 26)
    return (column(prefix) if prefix else "") + chr(65 + letter)


def generate(output: Path) -> None:
    output.mkdir(parents=True, exist_ok=True)

    def save(name: str, rows: list[str], bounds: str, after: str = "") -> None:
        sheet = worksheet(rows, bounds, after=after)
        write_zip(output / f"{name}.xlsx", package([("Report", "visible", sheet)]))

    columns = "ABCDEFGHIJKLMNOP"
    rows = [row(1, [inline(c + "1", "Heading " + c) for c in columns])]
    for r in range(2, 5002):
        cells = [number(f"{c}{r}", r * 16 + j) for j, c in enumerate(columns)]
        rows.append(row(r, cells, hidden=r % 101 == 0))
    save("dense", rows, "A1:P5001")

    rows = [row(1, [inline("A1", "Department"), inline("B1", "Amount")])]
    merges = []
    for r in range(2, 32002, 2):
        rows.append(row(r, [inline(f"A{r}", f"Group {r:05}"), number(f"B{r}", r)]))
        rows.append(row(r + 1, [number(f"B{r+1}", r + 1)]))
        merges.append(f'<mergeCell ref="A{r}:A{r+1}"/>')
    save("groups", rows, "A1:B32001", f'<mergeCells count="{len(merges)}">{"".join(merges)}</mergeCells>')

    rows = [row(r, [inline(f"{column(c)}{r}", "entry") for c in range(1, 12001)]) for r in (1, 2)]
    save("wide", rows, f"A1:{column(12000)}2")

    # Allow both builds to emit a complete one-shot stream for the merge case.
    (output / "limits.json").write_text('{"max_output_bytes":64000000}\n', encoding="utf-8")
    requests = {
        "context": dict(operation="chunks", with_context=True, chunk_bytes=512, page_size=3),
        "plain": dict(operation="chunks", chunk_bytes=512, page_size=3),
        "read": dict(operation="read", sheet="Report", range="B2:B5001",
                     cells_only=True, options=dict(page_size=10)),
        "wide": dict(operation="find", query="entry", context_radius=0, options=dict(page_size=100)),
    }
    for name, request in requests.items():
        (output / f"{name}.json").write_text(json.dumps(request), encoding="utf-8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    generate(parser.parse_args().output)
