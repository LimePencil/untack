import { readFile } from 'node:fs/promises';
import { promisify, types } from 'node:util';
import { WASI } from 'node:wasi';

const COMPLETE = 0;
const ERROR = 1;
const PARTIAL = 2;
const OUTPUT_LIMIT = 3;

const DEFAULT_MAX_OUTPUT_BYTES = 8 * 1024 * 1024;
const MAX_OUTPUT_BYTES = 64 * 1024 * 1024;

export async function loadUntack() {
  const run = await loadExporter();
  return function exportMarkdown(bytes, { maxOutputBytes = DEFAULT_MAX_OUTPUT_BYTES } = {}) {
    validateMaxOutputBytes(maxOutputBytes);
    const { status, output } = run(bytes, (wasm) => wasm.export_markdown_with_limit(maxOutputBytes));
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
    validateMaxOutputBytes(maxOutputBytes);

    const { output } = run(bytes, (wasm) =>
      wasm.export_workbook_with_limit_status(Number(charts), maxOutputBytes),
    );
    return JSON.parse(output);
  };
}

function validateMaxOutputBytes(maxOutputBytes) {
  if (!Number.isInteger(maxOutputBytes) || maxOutputBytes < 1 || maxOutputBytes > MAX_OUTPUT_BYTES) {
    throw new RangeError(`maxOutputBytes must be an integer between 1 and ${MAX_OUTPUT_BYTES}`);
  }
}

export async function loadUntackSpreadsheet() {
  const [module, { createUntackSpreadsheet }] = await Promise.all([
    loadModule(),
    import('./spreadsheet.mjs'),
  ]);
  return createUntackSpreadsheet(() => createExports(module));
}

async function readModuleBytes() {
  const url = new URL('./untack_markdown.wasm', import.meta.url);
  try {
    return await readFile(url);
  } catch (error) {
    if (error.code !== 'ENOENT') throw error;
  }
  const { brotliDecompress } = await import('node:zlib');
  const compressed = await readFile(new URL(url.href + '.br'));
  return promisify(brotliDecompress)(compressed, { maxOutputLength: 4 * 1024 * 1024 });
}

let modulePromise;
function loadModule() {
  modulePromise ??= readModuleBytes()
    .then(bytes => WebAssembly.compile(bytes))
    .catch(error => {
      modulePromise = undefined;
      throw error;
    });
  return modulePromise;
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
      case OUTPUT_LIMIT:
        throw Object.assign(new Error(output), { code: 'output_limit' });
      default:
        throw new Error(`Unexpected Untack WASM status ${status}`);
    }
  };
}
