import { readFile } from 'node:fs/promises';
import { types } from 'node:util';
import { WASI } from 'node:wasi';

const COMPLETE = 0;
const ERROR = 1;
const PARTIAL = 2;

export async function loadUntack() {
  const module = await WebAssembly.compile(
    await readFile(new URL('./untack_markdown.wasm', import.meta.url)),
  );
  const decoder = new TextDecoder('utf-8', { fatal: true });

  return function exportMarkdown(bytes) {
    if (!types.isUint8Array(bytes)) {
      throw new TypeError('Untack expects workbook bytes as a Uint8Array');
    }
    const length = bytes.byteLength;
    if (length > 0xffff_ffff) {
      throw new RangeError('Workbook byte length exceeds the WASM input range');
    }

    const wasi = new WASI({ version: 'preview1', returnOnExit: true });
    const instance = new WebAssembly.Instance(module, wasi.getImportObject());
    wasi.initialize(instance);

    const wasm = instance.exports;
    const input = wasm.input_buffer(length) >>> 0;
    let status = ERROR;
    if (input !== 0) {
      new Uint8Array(wasm.memory.buffer, input, length).set(bytes);
      status = wasm.export_markdown();
    }

    const output = decoder.decode(
      new Uint8Array(wasm.memory.buffer, wasm.output_ptr() >>> 0, wasm.output_len() >>> 0),
    );
    switch (status) {
      case COMPLETE:
        return { markdown: output, extractionStatus: 'complete_for_supported_scope' };
      case PARTIAL:
        return { markdown: output, extractionStatus: 'partial' };
      case ERROR:
        throw new Error(output);
      default:
        throw new Error(`Unexpected Untack WASM status ${status}`);
    }
  };
}
