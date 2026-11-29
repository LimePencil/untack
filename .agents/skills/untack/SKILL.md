---
name: untack
description: Use the Untack CLI or untack-core Rust library to search Excel and HanCell workbooks, cite saved values and formulas, export Markdown, or prepare passages for retrieval.
---

# Untack

Run `untack --help` to check that the CLI is available. If you know the path to an extracted binary, run it directly. Use `untack <command> --help` for flags.

## Answer a question about a workbook

1. If you know the cell range, go straight to `read`. Otherwise use `find --context 0` to locate a label or `sheets` to list sheet names, IDs, and bounds. If a label repeats, check the sheet and nearby cells before choosing a match.
2. Read the smallest useful range with `--cells-only`. Pass the sheet ID from the match with `--sheet-id`. Hidden sheets are included by default.
3. For a formula cell, distinguish the stored expression, any derived expression, and the saved result. Report unknown cache freshness as unknown. Cite the sheet and cell address. Keep the workbook hash and sheet ID from `source` when a citation needs to be checked later.

```bash
untack find fixtures/synthetic/settlement.cell --query "Travel allowance" --context 0
untack read fixtures/synthetic/settlement.cell --sheet-id sheet:2 --range B3:C3 --cells-only
```

For a repeated binary formula, read the destination first. Follow `formula.derived_expression.provenance.sources` with narrow reads when you need to verify the physical formula or group anchor.

Exit code 2 can still include usable results. Check `extraction_status` and `response_status` separately. Use the continuation when the response has another page.

## Export or index content

- Use `untack export report.xlsx --output report.md` for Markdown.
- Use `untack chunks report.xlsx --output report.jsonl` for retrieval. Index each record's `text` and retain its citation metadata. After retrieval, use `read --cells-only` on the cited range to verify the evidence.
- Use `extract` when the task needs the full workbook model.

## Use `untack-core` from Rust

Add the library as a Cargo path dependency. Point `path` at `crates/untack-core` in your Untack checkout, relative to the consumer's `Cargo.toml`. Use the [`rust-toolchain.toml`](../../../rust-toolchain.toml) version from that checkout.

```toml
[dependencies]
untack-core = { path = "../untack/crates/untack-core" }
serde_json = "1"
```

Use `extract::extract_path` or `extract::extract_bytes` for a canonical workbook. Reuse that workbook and the same `Limits` for multiple queries. The example reads `B3:C3` on `sheet:2` in the bundled settlement workbook, one cell per page. Pass the workbook path as the first argument. Each serialized `QueryItem` preserves its source, data, and any field windows. [Settlement workbook](../../../fixtures/synthetic/settlement.cell)

```rust
use std::{env, error::Error, io};
use untack_core::{
    extract,
    limits::Limits,
    query::{self, QueryOptions, ReadRequest},
};

fn main() -> Result<(), Box<dyn Error>> {
    let path = env::args_os().nth(1).ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "pass the workbook path")
    })?;
    let limits = Limits::default();
    let workbook = extract::extract_path(path, &limits)?;
    let mut request = ReadRequest {
        cells_only: true,
        options: QueryOptions {
            page_size: 1,
            ..QueryOptions::default()
        },
        sheet: "sheet:2".into(),
        range: "B3:C3".parse()?,
    };
    loop {
        let page = query::read_by_sheet_id(&workbook, &request, &limits)?;
        eprintln!("{:?} / {:?}", page.extraction_status, page.response_status);
        for item in page.items {
            println!("{}", serde_json::to_string(&item)?);
        }
        let Some(token) = page.continuation else {
            break;
        };
        request.options.continuation = Some(token);
    }
    Ok(())
}
```

- Use `query::find` to locate labels and `query::inspect` for workbook or sheet metadata. Take stable IDs from query sources or `workbook.sheets`. Hidden content is included by default.
- Check `extraction_status` and `response_status` independently. A complete page can come from a partially interpreted workbook. Keep the other request fields and workbook snapshot the same when resuming item pagination.
- Use `chunks::jsonl` or `chunks::ChunkPager` for retrieval. Keep each passage's source fields with its text and retrieve the cited cells from the canonical workbook to verify an answer.
- For saved-value Markdown, use `content::extract_saved_values_path`, then pass `content.workbook()` to `export::markdown`. Use canonical extraction when formula text or provenance matters. Formula caches have unknown freshness, and Untack reads saved data without recalculation.

### Reread a long field

Pass the long-text workbook as the argument and replace the example's `ReadRequest` and read loop with the block below. The first response has `continuation: null` because B4 is the only item. Its `response_status` is `truncated` because the default text window returns 256 of the field's 24,574 Unicode scalar values. The reread starts at `next_offset: 256`. [Long-text workbook](../../../fixtures/hancell/long-text-native.cell)

```rust
let mut request = ReadRequest {
    cells_only: true,
    options: QueryOptions::default(),
    sheet: "sheet1".into(),
    range: "B4".parse()?,
};
let page = query::read_by_sheet_id(&workbook, &request, &limits)?;
println!("{}", serde_json::to_string(&page)?);
if let Some(offset) = page
    .items
    .iter()
    .flat_map(|item| &item.text_windows)
    .find(|window| window.original_path == "/stored/value/value")
    .and_then(|window| window.next_offset)
{
    request.options.text_offset = offset;
    request.options.expected_file_hash = Some(page.file_hash);
    request.options.continuation = None;
    let next = query::read_by_sheet_id(&workbook, &request, &limits)?;
    println!("{}", serde_json::to_string(&next)?);
}
```

Use a window's `path` as the JSON pointer into returned `item.data` and `original_path` to identify the same field across slices. To recover the whole string, concatenate its chunks and follow `next_offset` until it is `None`. `text_offset` applies to all long strings in the request. For flat arrays or objects, set `array_offset` or `object_offset`. For a nested array or object, insert its `original_path` and `next_offset` into `window_offsets` to override the global collection offset. For any nonzero field offset, keep the original `expected_file_hash`. Clear `continuation` whenever window options change and start item pagination again.

See the [evidence schema](../../../docs/SCHEMA.md) for source fields and [resource limits](../../../docs/LIMITS.md) for budget settings.
