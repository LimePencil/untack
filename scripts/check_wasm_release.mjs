import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { copyFile, mkdtemp, open, readdir, readFile, rm, stat, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { WASI } from 'node:wasi';
import { brotliCompressSync } from 'node:zlib';

const [, , directory, version] = process.argv;
const folder = resolve(directory);
const cliRunner = fileURLToPath(new URL('./run_wasi_cli.mjs', import.meta.url));
const scratch = await mkdtemp(join(tmpdir(), 'untack-wasm-release-'));

async function cli(args) {
  const path = join(scratch, 'stdout');
  const errorPath = join(scratch, 'stderr');
  const stdout = await open(path, 'w');
  let status;
  try {
    const stderr = await open(errorPath, 'w');
    try {
      // Node 20 can crash while collecting WASI instances during CLI file access.
      status = await new Promise((resolve, reject) => {
        const child = spawn(process.execPath, ['--no-warnings', cliRunner, folder, scratch, ...args], {
          stdio: ['ignore', stdout.fd, stderr.fd],
        });
        child.once('error', reject);
        child.once('exit', (code, signal) => {
          if (signal) {
            reject(new Error(`WASI CLI exited with signal ${signal}`));
          } else {
            resolve(code);
          }
        });
      });
    } finally {
      await stderr.close();
    }
  } finally {
    await stdout.close();
  }
  return {
    status,
    stdout: await readFile(path, 'utf8'),
    stderr: await readFile(errorPath, 'utf8'),
  };
}

try {
  for (const [name, limit] of [['untack.wasm', 4 * 1024 * 1024], ['untack_markdown.wasm', 2304 * 1024]]) {
    const { size } = await stat(join(folder, name));
    assert.ok(size <= limit, `${name} is ${size} bytes, over the ${limit} byte release budget`);
  }
  const release = await cli(['--version']);
  assert.equal(release.status, 0);
  assert.equal(release.stdout.trim(), `untack ${version}`);
  const settlement = await cli(['export', '/workbooks/settlement.cell']);
  assert.equal(settlement.status, 0);
  assert.match(settlement.stdout, /Travel allowance\|12\|16/);

  const save = ['export', '/workbooks/settlement.cell', '--output', '/output/settlement.md'];
  const receipt = await cli(save);
  assert.equal(receipt.status, 0, receipt.stderr);
  assert.equal(JSON.parse(receipt.stdout).saved, true);
  const savedPath = join(scratch, 'settlement.md');
  assert.equal(await readFile(savedPath, 'utf8'), settlement.stdout);
  const overwrite = await cli(save);
  assert.equal(overwrite.status, 1);
  assert.equal(JSON.parse(overwrite.stderr).error.code, 'invalid_output');
  assert.equal(await readFile(savedPath, 'utf8'), settlement.stdout);
  assert.deepEqual((await readdir(scratch)).sort(), ['settlement.md', 'stderr', 'stdout']);

  const { loadUntack, loadUntackWorkbook, loadUntackSpreadsheet } = await import(
    pathToFileURL(join(folder, 'untack.mjs'))
  );
  const exportMarkdown = await loadUntack();
  const settlementBytes = await readFile(join(folder, 'settlement.cell'));
  const settlementHash = createHash('sha256').update(settlementBytes).digest('hex');
  assert.deepEqual(exportMarkdown(settlementBytes), {
    markdown: settlement.stdout,
    extractionStatus: 'complete_for_supported_scope',
  });

  const cell8 = await readFile(new URL('../fixtures/hancell/drawings-native.cell', import.meta.url));
  const partial = exportMarkdown(cell8);
  assert.equal(partial.extractionStatus, 'partial');
  assert.match(partial.markdown, /Ordinary worksheet value/);
  assert.match(partial.markdown, /한글 🚀/);
  const markdownBytes = Buffer.byteLength(partial.markdown, 'utf8');
  assert.ok(markdownBytes > partial.markdown.length);
  assert.deepEqual(exportMarkdown(cell8, { maxOutputBytes: markdownBytes }), partial);
  assert.throws(() => exportMarkdown(cell8, { maxOutputBytes: markdownBytes - 1 }), {
    code: 'output_limit',
  });
  assert.throws(() => exportMarkdown(cell8, { maxOutputBytes: 1 }), { code: 'output_limit' });
  assert.throws(() => exportMarkdown('settlement.cell'), TypeError);
  assert.throws(
    () => exportMarkdown(Buffer.from('invalid workbook')),
    error => error.constructor === Error && error.code === undefined,
  );
  assert.equal(exportMarkdown(settlementBytes).markdown, settlement.stdout);
  assert.equal(
    exportMarkdown(settlementBytes, { maxOutputBytes: 64 * 1024 * 1024 }).markdown,
    settlement.stdout,
  );
  const extractWorkbook = await loadUntackWorkbook();
  const extractSpreadsheet = await loadUntackSpreadsheet();
  const protectedCell = await readFile(new URL('../fixtures/hancell/protected-native.cell', import.meta.url));
  assert.throws(() => extractSpreadsheet(protectedCell), { code: 'encrypted' });
  const evidence = await cli(['extract', '/workbooks/settlement.cell']);
  assert.equal(evidence.status, 0, evidence.stderr);
  const expectedSettlement = JSON.parse(evidence.stdout);
  expectedSettlement.source.file_name = null;
  assert.deepEqual(extractWorkbook(settlementBytes), expectedSettlement);
  assert.equal(expectedSettlement.source.sha256, settlementHash);
  assert.equal(expectedSettlement.format, 'ooxml_spreadsheet');
  const archive = expectedSettlement.sheets.find(sheet => sheet.name === 'Archive');
  assert.equal(archive.visibility, 'hidden');
  assert.equal(archive.cells.find(cell => cell.address === 'B3').formula.cache.raw.text, '12');

  for (const [name, format] of [
    ['formula-escapes-shared-control.xlsx', 'ooxml_spreadsheet'],
    ['orders-biff8.xls', 'biff8_spreadsheet'],
    ['drawings-native.cell', 'han_cell2010_binary'],
  ]) {
    const fixture = new URL(`../fixtures/hancell/${name}`, import.meta.url);
    await copyFile(fixture, join(scratch, name));
    const reference = await cli(['extract', `/output/${name}`, '--charts']);
    assert.ok([0, 2].includes(reference.status), reference.stderr);
    const expected = JSON.parse(reference.stdout);
    expected.source.file_name = null;
    const bytes = await readFile(fixture);
    const result = extractWorkbook(bytes, { charts: true });
    assert.equal(result.format, format);
    assert.equal(result.extraction_status, reference.status === 2 ? 'partial' : 'complete_for_supported_scope');
    assert.ok(result.sheets.some(sheet => sheet.cells.length > 0));
    assert.deepEqual(result, expected);

    const projected = extractSpreadsheet(bytes, { charts: true });
    assert.equal(projected.file_hash, createHash('sha256').update(bytes).digest('hex'));
    assert.equal(projected.format, format);
    assert.equal(projected.extraction_status, result.extraction_status);
    assert.equal(projected.sheet_count, result.sheets.length);
    for (const [index, sheet] of projected.sheets.entries()) {
      assert.equal(sheet.part, result.sheets[index].part);
      assert.deepEqual(sheet.charts, result.sheets[index].charts ?? []);
      assert.deepEqual(sheet.drawing_text, result.sheets[index].drawing_text ?? []);
    }
  }

  const projection = extractSpreadsheet(settlementBytes);
  assert.equal(projection.schema_version, 1);
  assert.equal(projection.file_hash, settlementHash);
  assert.equal(projection.sheet_count, 2);
  assert.equal(projection.sheets[0].cells[0][2], 'Rate adjustment');
  assert.equal(projection.sheets[1].visibility, 'hidden');
  assert.deepEqual(
    projection.sheets[1].cells.find(([row, column]) => row === 3 && column === 2),
    [3, 2, '12', { kind: 'number' }],
  );
  const otherBytes = await readFile(new URL('../fixtures/synthetic/sparse-bounds.cell', import.meta.url));
  const other = extractSpreadsheet(otherBytes, { metadataOnly: true });
  assert.deepEqual(other.sheets.map(({ id }) => id), projection.sheets.map(({ id }) => id));
  assert.equal(other.file_hash, createHash('sha256').update(otherBytes).digest('hex'));
  assert.notEqual(other.file_hash, projection.file_hash);
  assert.deepEqual(extractSpreadsheet(settlementBytes, { expectedFileHash: settlementHash }), projection);
  assert.deepEqual(
    extractSpreadsheet(settlementBytes, { expectedFileHash: settlementHash.toUpperCase() }),
    projection,
  );
  assert.throws(() => extractSpreadsheet(otherBytes, { expectedFileHash: settlementHash }), {
    code: 'changed_input',
  });
  assert.throws(() => extractSpreadsheet.open(otherBytes, { expectedFileHash: settlementHash }), {
    code: 'changed_input',
  });
  const malformedInput = Buffer.from('invalid workbook');
  assert.throws(() => extractSpreadsheet(malformedInput, { expectedFileHash: null }), TypeError);
  for (const expectedFileHash of ['', '0'.repeat(63), 'g'.repeat(64), settlementHash + '\n']) {
    assert.throws(() => extractSpreadsheet.open(malformedInput, { expectedFileHash }), RangeError);
  }
  assert.throws(() => extractSpreadsheet(settlementBytes, {
    expectedFileHash: settlementHash,
    sheetIndex: 2,
  }), { code: 'invalid_selection' });
  assert.throws(() => extractSpreadsheet('settlement.cell'), TypeError);
  assert.throws(() => extractSpreadsheet(settlementBytes, { charts: 'yes' }), TypeError);
  assert.throws(() => extractSpreadsheet.open(settlementBytes, { recoverSheets: 'yes' }), TypeError);
  assert.throws(() => extractSpreadsheet.open(settlementBytes, { sheetLimit: 0 }), RangeError);
  assert.throws(() => extractSpreadsheet.open(settlementBytes, { inputProfile: 'other' }), RangeError);
  assert.deepEqual(extractSpreadsheet(settlementBytes, { inputProfile: 'large' }), projection);
  const capped = extractSpreadsheet(settlementBytes, { recoverSheets: true, sheetLimit: 1 });
  assert.equal(capped.file_hash, settlementHash);
  assert.equal(capped.sheet_count, 1);
  assert.equal(capped.sheets[0].order, 0);
  assert.ok(capped.diagnostics.some(({ code }) => code === 'sheet_limit_reached'));
  const prefix = extractSpreadsheet.open(settlementBytes, { recoverSheets: true, sheetLimit: 1 });
  try {
    assert.equal(prefix.sourceSheetCount, 2);
    assert.deepEqual(prefix.read(), capped);
  } finally {
    prefix.close();
  }

  const selected = extractSpreadsheet(settlementBytes, { sheetIndices: [1, 1, 99] });
  assert.equal(selected.file_hash, settlementHash);
  assert.equal(selected.sheet_count, 2);
  assert.deepEqual(selected.sheets.map(({ name, order }) => [name, order]), [['Summary', 0], ['Archive', 1]]);
  assert.deepEqual(selected.sheets[0].cells, []);
  assert.deepEqual(selected.sheets[1].cells, projection.sheets[1].cells);
  assert.deepEqual(
    extractSpreadsheet(settlementBytes, { sheetIndices: [1, 0] }),
    projection,
  );
  const catalog = extractSpreadsheet.open(settlementBytes, {
    sheetIndices: [], expectedFileHash: settlementHash,
  });
  try {
    assert.equal(catalog.sourceSheetCount, 2);
    const inventory = catalog.read();
    assert.equal(inventory.file_hash, settlementHash);
    assert.equal(inventory.sheet_count, 2);
    assert.deepEqual(catalog.read({ sheetIndex: 1, cellsOnly: true }).sheets[0].cells, []);
  } finally {
    catalog.close();
  }
  assert.throws(
    () => extractSpreadsheet.open(settlementBytes, { sheetIndices: new Uint32Array([0]) }),
    TypeError,
  );
  for (const sheetIndices of [[-1], [0.5], [2 ** 32], Array(257).fill(0)]) {
    assert.throws(() => extractSpreadsheet(settlementBytes, { sheetIndices }), RangeError);
  }

  // Exercise pending input and sheet indices on one reactor, independent of the loader.
  const reactorBytes = await readFile(join(folder, 'untack_markdown.wasm'));
  const reactor = await WebAssembly.compile(reactorBytes);
  function createExports() {
    const wasi = new WASI({ version: 'preview1', returnOnExit: true });
    const instance = new WebAssembly.Instance(reactor, wasi.getImportObject());
    wasi.initialize(instance);
    return instance.exports;
  }
  const wasm = createExports();
  const decodeOutput = () => new TextDecoder().decode(
    new Uint8Array(wasm.memory.buffer, wasm.output_ptr() >>> 0, wasm.output_len() >>> 0),
  );
  function stageWorkbook(bytes = settlementBytes) {
    const pointer = wasm.input_buffer(bytes.byteLength) >>> 0;
    assert.notEqual(pointer, 0);
    new Uint8Array(wasm.memory.buffer, pointer, bytes.byteLength).set(bytes);
  }
  function stageArchive() {
    const pointer = wasm.alloc_spreadsheet_sheets(1) >>> 0;
    assert.notEqual(pointer, 0);
    new DataView(wasm.memory.buffer).setUint32(pointer, 1, true);
  }
  stageWorkbook(cell8);
  assert.equal(wasm.export_markdown(), 2);
  assert.equal(decodeOutput(), partial.markdown);
  stageWorkbook(cell8);
  assert.equal(wasm.export_markdown_with_limit(markdownBytes - 1), 3);
  stageWorkbook(cell8);
  assert.equal(wasm.export_markdown_with_limit(0), 1);

  function copyOutput() {
    const bytes = new Uint8Array(wasm.memory.buffer, wasm.output_ptr() >>> 0, wasm.output_len() >>> 0);
    return Buffer.from(bytes);
  }
  stageWorkbook(cell8);
  assert.equal(wasm.export_workbook(1, 8 * 1024 * 1024), 2);
  const legacyWorkbook = copyOutput();
  const workbookJson = legacyWorkbook.toString('utf8');
  assert.match(workbookJson, /한글 🚀/);
  assert.ok(legacyWorkbook.length > workbookJson.length);
  assert.ok(workbookJson.endsWith('\n'));
  const chartOptions = { charts: true, maxOutputBytes: legacyWorkbook.length };
  const shortChartOptions = { ...chartOptions, maxOutputBytes: legacyWorkbook.length - 1 };
  const outputLimitMessage =
    'canonical JSON exceeds the output budget; use inspect, find, and read to recover bounded evidence, or raise the configured output limit';
  stageWorkbook(cell8);
  assert.equal(wasm.export_workbook(1, shortChartOptions.maxOutputBytes), 1);
  assert.equal(copyOutput().toString('utf8'), outputLimitMessage);
  stageWorkbook(cell8);
  assert.equal(wasm.export_workbook_with_limit_status(1, shortChartOptions.maxOutputBytes), 3);
  assert.equal(copyOutput().toString('utf8'), outputLimitMessage);
  stageWorkbook(cell8);
  assert.equal(wasm.export_workbook_with_limit_status(1, chartOptions.maxOutputBytes), 2);
  assert.deepEqual(copyOutput(), legacyWorkbook);
  const expectedWorkbook = JSON.parse(workbookJson);
  assert.deepEqual(extractWorkbook(cell8, chartOptions), expectedWorkbook);
  assert.throws(() => extractWorkbook(cell8, shortChartOptions), {
    code: 'output_limit',
    message: outputLimitMessage,
  });
  assert.deepEqual(extractWorkbook(cell8, chartOptions), expectedWorkbook);

  assert.equal(wasm.read_spreadsheet_file_hash(), 1);
  assert.equal(decodeOutput(), 'spreadsheet snapshot is closed');
  assert.equal(wasm.alloc_spreadsheet_sheets(0), 0);
  stageWorkbook();
  stageArchive();
  assert.equal(wasm.alloc_spreadsheet_sheets(257), 0);
  assert.equal(wasm.open_spreadsheet_with_selection(0, 0, 0, 0), 7);
  stageWorkbook();
  stageArchive();
  stageWorkbook();
  assert.equal(wasm.open_spreadsheet_with_selection(0, 0, 0, 0), 7);
  stageWorkbook();
  stageArchive();
  assert.equal(wasm.open_spreadsheet(0), 0);
  assert.equal(wasm.spreadsheet_source_sheet_count(), 2);
  assert.equal(wasm.output_len(), 0);
  assert.equal(wasm.read_spreadsheet_file_hash(), 0);
  assert.equal(wasm.output_len(), 64);
  assert.equal(decodeOutput(), settlementHash);
  assert.equal(wasm.read_spreadsheet(-1, 0, 0, 0, 8 * 1024 * 1024), 0);
  assert.deepEqual(JSON.parse(decodeOutput()), projection);
  wasm.close_spreadsheet();
  assert.equal(wasm.spreadsheet_source_sheet_count(), 0);
  assert.equal(wasm.read_spreadsheet_file_hash(), 1);

  const cell8Hash = createHash('sha256').update(cell8).digest('hex');
  stageWorkbook(cell8);
  assert.equal(wasm.open_spreadsheet(0), 2);
  assert.equal(wasm.read_spreadsheet_file_hash(), 2);
  assert.equal(decodeOutput(), cell8Hash);
  assert.deepEqual(extractSpreadsheet(cell8, { expectedFileHash: cell8Hash }), extractSpreadsheet(cell8));
  wasm.close_spreadsheet();

  const { createUntackSpreadsheet } = await import(pathToFileURL(join(folder, 'spreadsheet.mjs')));
  const legacyHost = createUntackSpreadsheet(() => {
    const exports = { ...createExports() };
    delete exports.read_spreadsheet_file_hash;
    delete exports.spreadsheet_source_sheet_count;
    return exports;
  });
  assert.deepEqual(legacyHost(settlementBytes), projection);
  assert.throws(() => legacyHost(settlementBytes, { expectedFileHash: settlementHash }), {
    code: 'unsupported',
  });
  let failedSnapshot;
  const checkCleanup = createUntackSpreadsheet(() => {
    failedSnapshot = createExports();
    return failedSnapshot;
  });
  assert.throws(() => checkCleanup.open(otherBytes, { expectedFileHash: settlementHash }), {
    code: 'changed_input',
  });
  assert.equal(failedSnapshot.read_spreadsheet_file_hash(), 1);

  assert.throws(
    () => extractSpreadsheet(Buffer.from('invalid workbook')),
    { code: 'unsupported' },
  );
  assert.throws(
    () => extractSpreadsheet(new Uint8Array(64 * 1024 * 1024 + 1)),
    { code: 'resource_limit' },
  );
  const snapshot = extractSpreadsheet.open(settlementBytes);
  try {
    assert.throws(() => snapshot.read({ maxOutputBytes: 64 }), { code: 'output_limit' });
    const inventory = snapshot.read({ metadataOnly: true });
    assert.equal(inventory.file_hash, settlementHash);
    assert.equal(inventory.sheet_count, 2);
    assert.ok(inventory.sheets.every(sheet => sheet.cells.length === 0));
    assert.throws(() => snapshot.read({ sheetIndex: 2 }), { code: 'invalid_selection' });
    assert.throws(() => snapshot.read({ startRow: 2 }), RangeError);
    assert.throws(() => snapshot.read({ sheetIndex: 1, startRow: 3, endRow: 1 }), RangeError);
    assert.throws(() => snapshot.read({ metadataOnly: true, cellsOnly: true }), RangeError);
    const window = snapshot.read({ sheetIndex: 1, startRow: 3, endRow: 3, cellsOnly: true });
    assert.equal(window.sheet_count, 2);
    assert.equal(window.sheets[0].order, 1);
    assert.deepEqual(window.sheets[0].cells, projection.sheets[1].cells.filter(([row]) => row === 3));
    const rowOptions = { sheetIndex: 1, startRow: 3, endRow: 3, cellsOnly: true };
    assert.deepEqual(
      snapshot.read({ ...rowOptions, endColumn: 2 }).sheets[0].cells,
      window.sheets[0].cells.slice(0, 2),
    );
    const right = snapshot.read({ ...rowOptions, startColumn: 3 });
    assert.equal(right.file_hash, settlementHash);
    assert.deepEqual(right.sheets[0].cells, window.sheets[0].cells.slice(2));
    assert.deepEqual(extractSpreadsheet(settlementBytes, { ...rowOptions, startColumn: 3 }), right);
    for (const [options, expected] of [
      [{ metadataOnly: true }, inventory],
      [{ ...rowOptions, startColumn: 3 }, right],
    ]) {
      const exactLimit = Buffer.byteLength(JSON.stringify(expected) + '\n');
      assert.throws(() => snapshot.read({ ...options, maxOutputBytes: exactLimit - 1 }), {
        code: 'output_limit',
      });
      assert.deepEqual(snapshot.read({ ...options, maxOutputBytes: exactLimit }), expected);
    }
    assert.throws(() => snapshot.read({ cellsOnly: true, startColumn: 1 }), RangeError);
    assert.throws(() => snapshot.read({ sheetIndex: 1, endColumn: 2 }), RangeError);
    assert.throws(() => snapshot.read({ ...rowOptions, startColumn: 2, endColumn: 1 }), RangeError);
    assert.throws(() => snapshot.read({ ...rowOptions, endColumn: 16_385 }), RangeError);
    assert.throws(() => snapshot.read({ ...rowOptions, startColumn: 3, maxOutputBytes: 64 }), {
      code: 'output_limit',
    });
    assert.deepEqual(snapshot.read(), projection);
  } finally {
    snapshot.close();
  }
  assert.throws(() => snapshot.read(), /closed/);

  assert.throws(() => extractWorkbook('settlement.cell'), TypeError);
  assert.throws(() => extractWorkbook(settlementBytes, { charts: 'yes' }), TypeError);
  for (const limit of [0, 1.5, 64 * 1024 * 1024 + 1]) {
    assert.throws(() => extractWorkbook(settlementBytes, { maxOutputBytes: limit }), RangeError);
    assert.throws(() => exportMarkdown(settlementBytes, { maxOutputBytes: limit }), RangeError);
  }
  assert.throws(() => extractWorkbook(settlementBytes, { maxOutputBytes: 1 }), {
    code: 'output_limit',
  });
  assert.throws(
    () => extractWorkbook(Buffer.from('invalid workbook'), { charts: true, maxOutputBytes: 1 }),
    error => error.constructor === Error && error.code === undefined,
  );
  const padded = Buffer.concat([Buffer.from([0]), settlementBytes]);
  assert.deepEqual(
    extractWorkbook(padded.subarray(1), { maxOutputBytes: 16 * 1024 * 1024 }),
    expectedSettlement,
  );
  assert.equal(exportMarkdown(settlementBytes).markdown, settlement.stdout);
  const readme = await readFile(join(folder, 'README.md'), 'utf8');
  const examples = [...readme.matchAll(/^```js\r?\n([\s\S]*?)^```$/gm)];
  assert.ok(examples.length >= 2);
  for (const file of ['untack.mjs', 'spreadsheet.mjs', 'settlement.cell']) {
    await copyFile(join(folder, file), join(scratch, file));
  }
  const rawPath = join(scratch, 'untack_markdown.wasm');
  const compressed = await import(pathToFileURL(join(scratch, 'untack.mjs')));
  const packed = brotliCompressSync(reactorBytes);
  console.log(`WASI reactor: ${reactorBytes.length} bytes raw, ${packed.length} bytes Brotli`);
  await writeFile(rawPath + '.br', packed);
  await writeFile(rawPath, 'invalid wasm');
  await assert.rejects(compressed.loadUntack(), WebAssembly.CompileError);
  await rm(rawPath);
  const [markdown, workbook, spreadsheet] = await Promise.all([
    compressed.loadUntack(), compressed.loadUntackWorkbook(), compressed.loadUntackSpreadsheet(),
  ]);
  assert.deepEqual(markdown(cell8), partial);
  assert.deepEqual(workbook(cell8, chartOptions), expectedWorkbook);
  assert.deepEqual(spreadsheet(settlementBytes), projection);
  await rm(rawPath + '.br');
  assert.deepEqual((await compressed.loadUntackWorkbook())(settlementBytes), expectedSettlement);

  await writeFile(rawPath, reactorBytes);
  const examplePath = join(scratch, 'README-example.mjs');
  for (const [, example] of examples) {
    await writeFile(examplePath, example);
    execFileSync(process.execPath, [examplePath], { cwd: scratch, stdio: 'pipe' });
  }
  await rm(join(scratch, 'spreadsheet.mjs'));
  await writeFile(examplePath, examples[0][1]);
  execFileSync(process.execPath, [examplePath], { cwd: scratch, stdio: 'pipe' });
  console.log('Verified WASI CLI, raw and Brotli loaders, Markdown, canonical and compact extraction, limit recovery, and README examples.');
} finally {
  await rm(scratch, { recursive: true, force: true });
}
