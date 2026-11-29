# Use Untack from Node.js

Download and extract the `wasm32-wasip1` release archive. Use Node.js 22 or later
with the built-in WASI Preview 1 runtime. Keep `untack.mjs` and
`untack_markdown.wasm` in the same directory.

Save the following example as `example.mjs` in that directory and run
`node example.mjs`. The archive includes `settlement.cell`.

```js
import { readFile } from 'node:fs/promises';
import { loadUntack } from './untack.mjs';

const exportMarkdown = await loadUntack();
const workbook = await readFile(new URL('./settlement.cell', import.meta.url));
const { markdown, extractionStatus } = exportMarkdown(workbook);
console.log(extractionStatus);
console.log(markdown);
```

`loadUntack()` compiles the module for reuse. Each call to `exportMarkdown`
accepts a `Uint8Array` or Node.js `Buffer` and runs in its own WASM instance.
The call is synchronous. It returns saved cell content as Markdown, with
`extractionStatus` set to `complete_for_supported_scope` or `partial`. It throws
on failed extraction and applies the same default input, output, and processing
limits as the CLI.

The archive also includes `untack.wasm`, the full Untack CLI for WASI Preview 1
runtimes. Give the runtime access to the workbook directory when using the CLI.
To save output to a file, choose a new path in a writable directory that
supports hard links.
