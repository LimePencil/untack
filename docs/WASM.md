# Use Untack from Node.js

Extract the `wasm32-wasip1` release archive. Use Node.js 20 or later with
built-in WASI Preview 1. Keep `untack.mjs` and `untack_markdown.wasm` in the
same directory.

## Extract structured workbook data

Save the following as `example.mjs` beside the module. Run `node example.mjs`.

```js
import { readFile } from 'node:fs/promises';
import { loadUntackWorkbook } from './untack.mjs';

const extractWorkbook = await loadUntackWorkbook();
const bytes = await readFile(new URL('./settlement.cell', import.meta.url));
const workbook = extractWorkbook(bytes, { charts: true });

console.log(workbook.format, workbook.extraction_status);
for (const sheet of workbook.sheets) {
  console.log(sheet.name, sheet.cells.length);
}
```

`loadUntackWorkbook()` compiles the module once. The returned function accepts a
`Uint8Array` or Node.js `Buffer` and runs synchronously in a fresh Wasm instance.
It returns Untack's canonical workbook object with original cell addresses,
saved values and formula caches, merges, sheet metadata, and diagnostics.
The workbook includes the hash of the input bytes. Its source filename is
`null` because this API receives bytes.

Set `charts: true` to include saved chart data when supported. Chart extraction
defaults to off. The serialized workbook is limited to 8 MiB by default.
Set `maxOutputBytes` to a positive integer up to 64 MiB to change the output
limit. The default input and processing limits still apply.

Read `extraction_status` and diagnostics to identify partial extraction. Invalid
input and resource-limit failures throw an error.

## Export Markdown

```js
import { readFile } from 'node:fs/promises';
import { loadUntack } from './untack.mjs';

const exportMarkdown = await loadUntack();
const bytes = await readFile(new URL('./settlement.cell', import.meta.url));
const { markdown, extractionStatus } = exportMarkdown(bytes);
console.log(markdown, extractionStatus);
```

The function accepts the same byte inputs as structured extraction. It returns
saved cell content as Markdown and reports `complete_for_supported_scope` or
`partial`. Failed extraction throws an error.

## Run the WASI CLI

The archive also contains `untack.wasm` for WASI Preview 1 runtimes. Give the
runtime access to the workbook directory. To save output to a file, choose a
new path in a writable directory that supports hard links.

When using Node.js 20 to host the WASI CLI, start each CLI invocation in a
separate process. Node's WASI runtime can crash when it repeatedly starts CLI
instances in one process. The byte-based loaders above can be reused normally.
