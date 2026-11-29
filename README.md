# Untack

[한국어](README.ko.md)

A read-only Rust library and CLI for extracting saved spreadsheet context for agents, with original-file hashes and cell citations.

[![Watch the 20-second Untack demo tracing a spreadsheet row from lookup to citation](docs/media/untack-demo.jpg)](docs/media/untack-demo.mp4?raw=1)

[Watch the demo (MP4, 20 seconds)](docs/media/untack-demo.mp4?raw=1)

Inputs are detected by content: OOXML workbooks (including supported Strict and pre-release variants), HanCell Cell8 binary `.cell`, Excel BIFF2–8/Nexcel workbooks, and Excel 2002/2003 XML Spreadsheet files. Selected password-to-open schemes work with an explicit password. Acceptance does not mean every stored feature is interpreted; inspect each document's coverage. See the [capability matrix](docs/CAPABILITIES.md) for boundaries.

Number formats, merges and visibility remain because they affect content meaning. Worksheet pictures are listed and can be saved with `untack images`. Use `untack extract workbook.xlsx --charts` for saved chart data. Fonts, colors, fills, borders, table styling and conditional formatting are omitted.

## Install

Download the archive for your platform from [GitHub Releases](https://github.com/LimePencil/untack/releases). Check its SHA-256 against `SHA256SUMS` on the release page. Extract the archive and open a terminal in the directory containing the executable and `settlement.cell`.

Use the `wasm32-wasip1` archive to [call Untack from Node.js](docs/WASM.md) with workbook bytes and get Markdown back.

## Choose an output

| What you need | Command | What to consume |
| --- | --- | --- |
| Find a label and read the cells around it | `find`, `read --cells-only` | Saved values, formula text, sheet visibility, and cell citations |
| Build a search index | `chunks` | One JSON record per passage. Embed its `text` and store the rest as citation metadata |
| Read the workbook as a document | `export` | Markdown with saved values and readable tables |
| Audit everything the reader retained | `extract` | Canonical JSON with workbook and sheet metadata, cell records, coverage and diagnostics |

For a question about a specific cell, start with `find` and pass the smallest
range that answers it to `read --cells-only`. For passages with source
addresses, start with `chunks` and read just the cited cells.

## Read a saved formula

Run these commands from the extracted archive directory on Linux or macOS.

```bash
./untack find settlement.cell --query "Travel allowance" --context 0
./untack read settlement.cell --sheet sheet:2 --range B3:C3 --cells-only
```

In Windows PowerShell, run the same lookup with `untack.exe`.

```powershell
.\untack.exe find settlement.cell --query "Travel allowance" --context 0
.\untack.exe read settlement.cell --sheet sheet:2 --range B3:C3 --cells-only
```

The match locates the label at `Archive!A3` on `sheet:2`. The range read reports
that the sheet is hidden. B3 stores `B4*2` and the saved result 12. C3 stores
the saved result 16 and has empty formula text. The reader supplies `C4*2` in a
separate derived-expression field. Both caches have unknown freshness. Cite each
cell with its `source` fields for the workbook hash, sheet ID, and address.

To index the same workbook, run `./untack chunks settlement.cell --output settlement.jsonl`
on Linux or macOS. Use `.\untack.exe` in PowerShell.
After retrieving a passage, use its sheet ID and coordinates with
`read --cells-only` to check the underlying cells. Use `read` or `inspect`
when a question depends on merges, names, or other workbook metadata.

Use `sheets` to discover names and ranges, `inspect` for coverage and metadata, and `extract` for the canonical JSON model. To save a workbook as Markdown, run `untack export report.cell --output report.md`. `view` and `read-table` provide bounded HTML and table views. `session` answers repeated queries from one workbook snapshot.

Evidence queries emit JSON and `chunks` emits JSON Lines. Exit `0` means complete supported extraction and response, `2` means usable partial extraction or response truncation, and `1` means failure. `export` emits Markdown unless saving to a file. Hidden content is included by default. Formula results are saved values of unknown freshness; formulas, macros, external links and DDE services are never executed. Native visual rendering and workbook editing are outside the scope.

- [Documentation index](docs/README.md): current references and historical evidence
- [CLI guide](docs/CLI.md): all commands, flags, passwords, pagination and sessions
- [Changelog](CHANGELOG.md)
- [Current status](docs/CURRENT_STATUS.md): latest coverage report and remaining limits
- [Development](docs/DEVELOPMENT.md): reproducible public checks and private-data prerequisites
- [Contributing](CONTRIBUTING.md): bug reports and pull requests

Run the public check runner with `python3 scripts/check_project.py`. Genuine workbook corpora and some historical artifacts remain local; dated reports retain their original measurements and executable identities.

To install from a checkout, run `cargo install --path crates/untack-cli --locked`
with the pinned Rust 1.99.0 toolchain and a platform C linker. Run the examples
with `untack` on your `PATH` and `fixtures/synthetic/settlement.cell` as the input.

Untack is available under the [MIT License](LICENSE). See [third-party notices](third_party/UNICODE-NOTICE.txt) for the Unicode data.
