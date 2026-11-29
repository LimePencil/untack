import { readFile } from 'node:fs/promises';
import { types } from 'node:util';
import { WASI } from 'node:wasi';

const COMPLETE = 0;
const ERROR = 1;
const PARTIAL = 2;

const DEFAULT_MAX_OUTPUT_BYTES = 8 * 1024 * 1024;
const MAX_OUTPUT_BYTES = 64 * 1024 * 1024;

export async function loadUntack() {
  const run = await loadExporter();
  return function exportMarkdown(bytes) {
    const { status, output } = run(bytes, (wasm) => wasm.export_markdown());
    return {
      markdown: output,
      extractionStatus: status === COMPLETE ? 'complete_for_supported_scope' : 'partial',
    };
  };
}

export async function loadUntackWorkbook() {
  const run = await loadExporter();
  return function extractWorkbook(bytes, { charts = false, maxOutputBytes = DEFAULT_MAX_OUTPUT_BYTES } = {}) {
    if (typeof charts !== 'boolean') {
      throw new TypeError('charts must be a boolean');
    }
    if (!Number.isInteger(maxOutputBytes) || maxOutputBytes < 1 || maxOutputBytes > MAX_OUTPUT_BYTES) {
      throw new RangeError(`maxOutputBytes must be an integer between 1 and ${MAX_OUTPUT_BYTES}`);
    }

    const { output } = run(bytes, (wasm) => wasm.export_workbook(Number(charts), maxOutputBytes));
    return JSON.parse(output);
  };
}

export async function loadUntackSpreadsheet() {
  const [module, { createUntackSpreadsheet }] = await Promise.all([
    loadModule(),
    import('./spreadsheet.mjs'),
  ]);
  return createUntackSpreadsheet(() => createExports(module));
}

async function loadModule() {
  return WebAssembly.compile(
    await readFile(new URL('./untack_markdown.wasm', import.meta.url)),
  );
}

function createExports(module) {
  const wasi = new WASI({ version: 'preview1', returnOnExit: true });
  const instance = new WebAssembly.Instance(module, wasi.getImportObject());
  wasi.initialize(instance);
  return instance.exports;
}

async function loadExporter() {
  const module = await loadModule();
  const decoder = new TextDecoder('utf-8', { fatal: true });

  return function run(bytes, exportWorkbook) {
    if (!types.isUint8Array(bytes)) {
      throw new TypeError('Untack expects workbook bytes as a Uint8Array');
    }
    const length = bytes.byteLength;
    if (length > 0xffff_ffff) {
      throw new RangeError('Workbook byte length exceeds the WASM input range');
    }

    const wasm = createExports(module);
    const input = wasm.input_buffer(length) >>> 0;
    let status = ERROR;
    if (input !== 0) {
      new Uint8Array(wasm.memory.buffer, input, length).set(bytes);
      status = exportWorkbook(wasm);
    }

    const output = decoder.decode(
      new Uint8Array(wasm.memory.buffer, wasm.output_ptr() >>> 0, wasm.output_len() >>> 0),
    );
    switch (status) {
      case COMPLETE:
      case PARTIAL:
        return { status, output };
      case ERROR:
        throw new Error(output);
      default:
        throw new Error(`Unexpected Untack WASM status ${status}`);
    }
  };
}
