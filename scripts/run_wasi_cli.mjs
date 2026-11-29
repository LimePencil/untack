import { readFile } from 'node:fs/promises';
import { join } from 'node:path';
import { WASI } from 'node:wasi';

const [, , folder, scratch, ...args] = process.argv;
const wasi = new WASI({
  version: 'preview1',
  args: ['untack', ...args],
  preopens: { '/workbooks': folder, '/output': scratch },
  returnOnExit: true,
});
const binary = await readFile(join(folder, 'untack.wasm'));
const { instance } = await WebAssembly.instantiate(binary, wasi.getImportObject());
process.exitCode = wasi.start(instance);
