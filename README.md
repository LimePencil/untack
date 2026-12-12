# Untack

[한국어](README.ko.md)

Untack is a read-only CLI and Rust library for inspecting native HanCell Cell8 and Excel workbooks, CSV and TSV files.

https://github.com/user-attachments/assets/a09ac90c-bdfb-4439-b0ee-64e9bccaf24d

[Download the native HanCell Cell8 demo (MP4, 22 seconds)](docs/media/untack-demo.mp4?raw=1)

Cell results include saved values, formula evidence, and a citation with the original file's SHA-256 hash, sheet ID, and cell address.

## Quickstart

Download the CLI archive for your platform from [GitHub Releases](https://github.com/LimePencil/untack/releases). Compare the archive's SHA-256 hash with `SHA256SUMS` on the release page. Extract the archive and open a terminal in the directory that contains the executable. If the archive does not include the native Cell8 sample, download [linked-report-native.cell](fixtures/hancell/linked-report-native.cell?raw=1) into that directory.

On Linux x86-64, the `x86_64-unknown-linux-gnu` archive is tested on Ubuntu 22.04. The static `x86_64-unknown-linux-musl` archive runs without glibc. When available, use it on older systems such as Ubuntu 20.04 or AlmaLinux 8.

The sample report links to another workbook. Read the six formula results saved in the report itself.

**Linux or macOS**

```bash
./untack read linked-report-native.cell --sheet "Linked Report" --range B2:B7 --cells-only
```

**Windows PowerShell**

```powershell
.\untack.exe read linked-report-native.cell --sheet "Linked Report" --range B2:B7 --cells-only
```

The command prints JSON and exits with code `2`. The `extraction_status` is `partial` for the workbook, which contains unsupported Cell8 extension records. The `response_status` is `complete` because all six requested cells are present.

The saved result in `B2` is `23`, and its freshness is unknown. Untack reconstructs `'[source-native.cell]Source Data'!$B$2` from the report's binary formula tokens and returns it in the cell item's `data.formula.derived_expression.value`. The example includes only the report, so the linked workbook is absent.

To cite `B2`, use `source.file_hash` for the original report's SHA-256 hash, `source.sheet_id` for `sheet2`, and `source.range` for `B2`.

## Choose a command

| What you need | Command | What you get |
| --- | --- | --- |
| Find a label and check nearby cells | `find`, `read --cells-only` | Saved values, formula text, sheet visibility, and cell citations |
| Build a search index | `chunks` | One JSON record per passage with text to embed and source locations to keep as metadata |
| Read the workbook as a document | `export` | Markdown with saved values and readable tables |
| Inspect the full extraction | `extract` | JSON with the full workbook model, including cells, metadata, coverage, and diagnostics |

To read saved chart data with source citations, run `untack charts workbook.xlsx`.

To save passages from the OOXML example workbook `settlement.cell`, run `./untack chunks settlement.cell --output settlement.jsonl` on Linux or macOS. Use `.\untack.exe` in PowerShell. Untack saves the passages as JSON Lines in `settlement.jsonl` and prints a JSON receipt to standard output. After retrieving a passage, pass its sheet ID and cell range to `read --cells-only` to verify the source cells.

Use `chunks --with-context` to keep the file format, sheet name, cell addresses and tentative labels with each passage. Index `context_text` and retain the original record for verification. See [document context](docs/CLI.md#document-context) and [retrieval evaluation](docs/RETRIEVAL.md).

For UTF-8 text, select [CSV or TSV](docs/CLI.md#csv-and-tsv) explicitly. For example, `./untack chunks expenses.csv --input-format csv --with-context` preserves leading zeros and treats formulas as literal text. Node.js consumers can [index passages and verify cells](docs/WASM.md#index-passages-from-one-snapshot) from one open snapshot.

## Documentation

- [Supported formats and extraction limits](docs/CAPABILITIES.md)
- [CLI commands, output formats, exit codes, and sessions](docs/CLI.md)
- [Extract Markdown or structured workbook data from Node.js](docs/WASM.md)
- [Documentation index and research reports](docs/README.md)
- [Current status](docs/CURRENT_STATUS.md)
- [Development and public checks](docs/DEVELOPMENT.md)
- [Contributing](CONTRIBUTING.md)
- [Changelog](CHANGELOG.md)

To install from a checkout, run `cargo install --path crates/untack-cli --locked` with the pinned Rust 1.99.0 toolchain and a platform C linker. For the quickstart, call `untack` from your `PATH` and use `fixtures/hancell/linked-report-native.cell` as input.

Untack is available under the [MIT License](LICENSE). See [third-party notices](third_party/UNICODE-NOTICE.txt) for the Unicode data.
