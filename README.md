# Untack

[한국어](README.ko.md)

Untack is a read-only CLI and Rust library for looking up saved cell values and formulas in Excel and HanCell workbooks. Cell query results include the original file's SHA-256 hash, sheet ID, and cell address.

## Quickstart

Download the CLI archive for your platform from [GitHub Releases](https://github.com/LimePencil/untack/releases). Compare the archive's SHA-256 hash with `SHA256SUMS` on the release page. Extract the archive and open a terminal in the directory that contains the executable and the bundled `settlement.cell` workbook.

### Find the label

**Linux or macOS**

```bash
./untack find settlement.cell --query "Travel allowance" --context 0
```

**Windows PowerShell**

```powershell
.\untack.exe find settlement.cell --query "Travel allowance" --context 0
```

The match is at `Archive!A3`. Its `source.sheet_id` is `sheet:2` and its `source.range` is `A3`.

### Read the cells next to the label

Pass the returned sheet ID to `--sheet-id`. The two cells to the right of `A3` are `B3:C3`.

**Linux or macOS**

```bash
./untack read settlement.cell --sheet-id sheet:2 --range B3:C3 --cells-only
```

**Windows PowerShell**

```powershell
.\untack.exe read settlement.cell --sheet-id sheet:2 --range B3:C3 --cells-only
```

The response reports `read_scope.sheet_visibility` as `hidden`. `B3` has stored formula text `B4*2` and a saved result of 12. `C3` has a saved result of 16 and empty formula text. Untack provides its reconstructed formula, `C4*2`, in a separate field. The freshness of both saved results is unknown. To cite a cell, use the workbook hash, sheet ID, and address from its `source` object.

[![Watch the 20-second Untack demo tracing a spreadsheet row from lookup to citation](docs/media/untack-demo.jpg)](docs/media/untack-demo.mp4?raw=1)

[Watch the demo (MP4, 20 seconds)](docs/media/untack-demo.mp4?raw=1)

## Choose a command

| What you need | Command | What you get |
| --- | --- | --- |
| Find a label and check nearby cells | `find`, `read --cells-only` | Saved values, formula text, sheet visibility, and cell citations |
| Build a search index | `chunks` | One JSON record per passage with text to embed and source locations to keep as metadata |
| Read the workbook as a document | `export` | Markdown with saved values and readable tables |
| Inspect the full extraction | `extract` | JSON with the full workbook model, including cells, metadata, coverage, and diagnostics |

To extract saved chart data, run `untack extract workbook.xlsx --charts`.

To save passages from the example workbook, run `./untack chunks settlement.cell --output settlement.jsonl` on Linux or macOS. Use `.\untack.exe` in PowerShell. Untack saves the passages as JSON Lines in `settlement.jsonl` and prints a JSON receipt to standard output. After retrieving a passage, pass its sheet ID and cell range to `read --cells-only` to verify the source cells.

## Documentation

- [Supported formats and extraction limits](docs/CAPABILITIES.md)
- [CLI commands, output formats, exit codes, and sessions](docs/CLI.md)
- [Extract Markdown or structured workbook data from Node.js](docs/WASM.md)
- [Documentation index and research reports](docs/README.md)
- [Current status](docs/CURRENT_STATUS.md)
- [Development and public checks](docs/DEVELOPMENT.md)
- [Contributing](CONTRIBUTING.md)
- [Changelog](CHANGELOG.md)

To install from a checkout, run `cargo install --path crates/untack-cli --locked` with the pinned Rust 1.99.0 toolchain and a platform C linker. For the quickstart, call `untack` from your `PATH` and use `fixtures/synthetic/settlement.cell` as input.

Untack is available under the [MIT License](LICENSE). See [third-party notices](third_party/UNICODE-NOTICE.txt) for the Unicode data.
