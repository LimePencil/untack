import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { copyFile, mkdtemp, open, readdir, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { WASI } from 'node:wasi';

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

function checkChunkIteration(snapshot, records, projection) {
  const buffered = snapshot.iterChunks();
  assert.deepEqual(buffered.next().value, records[0]);
  const interrupted = snapshot.iterChunks({ pageSize: 1 });
  assert.deepEqual(interrupted.next().value, records[0]);
  assert.throws(() => buffered.next(), /replaced/);

  const options = { pageSize: 0 };
  const current = snapshot.iterChunks(options);
  options.pageSize = 1;
  assert.deepEqual(current.next().value, records[0]);
  interrupted.return();
  options.sheetIndex = 0;
  assert.deepEqual(snapshot.read(), projection);
  assert.deepEqual(snapshot.chunks(), records);
  assert.deepEqual([...current], records.slice(1));

  const finalPageBytes = Buffer.byteLength(JSON.stringify({ records: records.slice(1), more: false }) + '\n');
  const limited = snapshot.iterChunks({ maxOutputBytes: finalPageBytes - 1 });
  assert.deepEqual(limited.next().value, records[0]);
  assert.throws(() => limited.next(), { code: 'output_limit' });
  assert.deepEqual([...snapshot.iterChunks({ maxOutputBytes: finalPageBytes })], records);
  for (const pageSize of [0, 1.5, 1001, '1']) {
    assert.throws(() => snapshot.iterChunks({ pageSize }).next(), RangeError);
  }
}

try {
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

    const stream = await cli([
      'chunks', `/output/${name}`, '--with-context', '--include-pictures', '--chunk-bytes', '96',
    ]);
    assert.ok([0, 2].includes(stream.status), stream.stderr);
    const expectedChunks = stream.stdout.trimEnd().split('\n').map(line => JSON.parse(line));
    const options = { withContext: true, includePictures: true, chunkBytes: 96 };
    const snapshot = extractSpreadsheet.open(bytes, { expectedFileHash: projected.file_hash });
    try {
      const maxOutputBytes = Buffer.byteLength(stream.stdout);
      assert.throws(() => snapshot.chunks({ ...options, maxOutputBytes: maxOutputBytes - 1 }), {
        code: 'output_limit',
      });
      const chunks = snapshot.chunks({ ...options, maxOutputBytes });
      assert.deepEqual(chunks, expectedChunks);
      assert.deepEqual([...snapshot.iterChunks({ ...options, pageSize: 1 })], expectedChunks);
      assert.ok(chunks.every(record => record.file_hash === projected.file_hash));
      if (format === 'han_cell2010_binary') {
        assert.ok(chunks.some(r => r.kind === 'drawing' && r.text === '한글 🚀' && r.anchor === 'D3:E5'));
        assert.ok(chunks.some(r => r.kind === 'picture' && r.image_id === 'image1'));
        const visible = snapshot.chunks({ excludeHidden: true });
        assert.ok(visible.some(r => r.text === '한글 🚀'));
        assert.ok(visible.every(r => !r.hidden && r.kind !== 'picture'));
        const area = { sheetIndex: 0, startRow: 5, endRow: 5, startColumn: 5, endColumn: 5 };
        const anchored = snapshot.chunks(area);
        assert.deepEqual(anchored.map(r => r.text), ['Review note', '한글 🚀']);
        assert.deepEqual([...snapshot.iterChunks({ ...area, pageSize: 1 })], anchored);
      }
    } finally {
      snapshot.close();
    }
  }

  const projection = extractSpreadsheet(settlementBytes);
  assert.equal(projection.schema_version, 1);
  assert.equal(projection.file_hash, settlementHash);
  assert.equal(projection.sheet_count, 2);
  assert.equal(projection.sheets[0].cells[0][2], 'Rate adjustment');
  assert.equal(projection.sheets[1].visibility, 'hidden');
  for (const [inputFormat, delimiter] of [['csv', ','], ['tsv', '\t']]) {
    const data = Buffer.from(`\uFEFFID${delimiter}도시${delimiter}메모\r\n001${delimiter}"서울\n부산"${delimiter}=2+3\r\n`);
    const hash = createHash('sha256').update(data).digest('hex');
    assert.throws(() => extractSpreadsheet(data), { code: 'unsupported' });
    assert.throws(() => extractSpreadsheet.open(data, { inputFormat, expectedFileHash: settlementHash }),
      { code: 'changed_input' });
    const options = { inputFormat, expectedFileHash: hash };
    const view = extractSpreadsheet(data, options);
    assert.equal(view.format, inputFormat);
    assert.equal(view.sheets[0].id, `${inputFormat}:1`);
    assert.deepEqual(view.sheets[0].cells.slice(3), [[2, 1, '001'], [2, 2, '서울\n부산'], [2, 3, '=2+3']]);
    assert.deepEqual(extractSpreadsheet(data, { ...options, sheetIndices: [] }).sheets[0].cells, []);
    const snapshot = extractSpreadsheet.open(data, { ...options, sheetIndices: [0] });
    try {
      const [record] = snapshot.chunks({ sheetIndex: 0, startRow: 2, withContext: true });
      assert.equal(record.file_hash, hash);
      assert.equal(record.sheet_id, view.sheets[0].id);
      assert.equal(record.text, '001\t서울\n부산\t=2+3');
      assert.doesNotMatch(record.context_text, /first row|메모/);
      const passages = snapshot.chunks({ withContext: true, chunkBytes: 24 });
      assert.deepEqual([...snapshot.iterChunks({ withContext: true, chunkBytes: 24, pageSize: 1 })], passages);
      assert.match(passages.at(-1).context_text, /first row A1="ID" B1="도시" C1="메모"/);
      assert.deepEqual(record.cells.map(cell => cell.address), ['A2', 'B2', 'C2']);
      assert.deepEqual(snapshot.read(), view);
    } finally {
      snapshot.close();
    }
  }
  assert.throws(() => extractSpreadsheet(settlementBytes, { inputFormat: 'xls' }), RangeError);
  assert.throws(() => extractSpreadsheet(Buffer.from('"unclosed'), { inputFormat: 'csv' }),
    { code: 'invalid_workbook' });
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
    const inventory = catalog.read();
    assert.equal(inventory.file_hash, settlementHash);
    assert.equal(inventory.sheet_count, 2);
    assert.deepEqual(catalog.read({ sheetIndex: 1, cellsOnly: true }).sheets[0].cells, []);
    assert.deepEqual(catalog.chunks(), []);
    assert.deepEqual([...catalog.iterChunks()], []);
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
  const reactor = await WebAssembly.compile(await readFile(join(folder, 'untack_markdown.wasm')));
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
  stageWorkbook(Buffer.from('ID,도시\n001,서울'));
  assert.equal(wasm.open_delimited_spreadsheet(123, 0), 7);
  assert.equal(wasm.read_spreadsheet_file_hash(), 1);
  assert.equal(wasm.open_delimited_spreadsheet(44, 0), 1);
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
  assert.equal(wasm.output_len(), 0);
  assert.equal(wasm.read_spreadsheet_file_hash(), 0);
  assert.equal(wasm.output_len(), 64);
  assert.equal(decodeOutput(), settlementHash);
  assert.equal(wasm.read_spreadsheet(-1, 0, 0, 0, 8 * 1024 * 1024), 0);
  assert.deepEqual(JSON.parse(decodeOutput()), projection);
  function readRawChunks({
    startRow = 0, endRow = 0, withContext = 0, chunkBytes = 2048, maxOutputBytes = 8192,
  } = {}) {
    return wasm.read_spreadsheet_chunks(
      0, startRow, endRow, 0, 0, 0, 0, withContext, chunkBytes, maxOutputBytes,
    );
  }
  assert.equal(readRawChunks({ startRow: 2, endRow: 1 }), 7);
  assert.equal(readRawChunks({ withContext: 2 }), 7);
  assert.equal(readRawChunks({ chunkBytes: 3 }), 7);
  assert.equal(readRawChunks({ maxOutputBytes: 0 }), 7);
  const startPage = size => wasm.start_spreadsheet_chunks(-1, 0, 0, 0, 0, 0, 0, 0, 2048, 8192, size);
  assert.equal(startPage(0), 7);
  assert.equal(startPage(1001), 7);
  assert.equal(readRawChunks(), 0);
  const firstRecord = JSON.parse(decodeOutput());
  assert.equal(startPage(1), 0);
  assert.equal(decodeOutput(), JSON.stringify({ records: [firstRecord], more: true }) + '\n');
  wasm.cancel_spreadsheet_chunks();
  assert.equal(wasm.output_len(), 0);
  assert.notEqual(wasm.next_spreadsheet_chunks(), 0);
  wasm.close_spreadsheet();
  assert.equal(wasm.read_spreadsheet_file_hash(), 1);
  assert.equal(readRawChunks(), 1);

  const stagedCsv = Buffer.from('sku,stock\n00042,17');
  for (const inspectPrevious of [
    () => assert.equal(wasm.read_spreadsheet_file_hash(), 0),
    () => assert.equal(wasm.read_spreadsheet(0, 0, 0, 0, 8192), 0),
    () => assert.equal(readRawChunks(), 0),
    () => assert.equal(startPage(1), 0),
    () => wasm.close_spreadsheet(),
  ]) {
    stageWorkbook();
    assert.equal(wasm.open_spreadsheet(0), 0);
    stageWorkbook(stagedCsv);
    assert.notEqual(wasm.alloc_spreadsheet_sheets(0), 0);
    inspectPrevious();
    assert.equal(wasm.open_delimited_spreadsheet(44, 0), 0);
    assert.notEqual(wasm.next_spreadsheet_chunks(), 0);
    assert.equal(readRawChunks(), 0);
    assert.equal(wasm.output_len(), 0);
    wasm.close_spreadsheet();
  }
  stageWorkbook(stagedCsv);
  assert.equal(wasm.alloc_spreadsheet_sheets(257), 0);
  assert.equal(wasm.open_delimited_spreadsheet(44, 0), 7);

  const cell8Hash = createHash('sha256').update(cell8).digest('hex');
  stageWorkbook(cell8);
  assert.equal(wasm.open_spreadsheet(0), 2);
  assert.equal(wasm.read_spreadsheet_file_hash(), 2);
  assert.equal(decodeOutput(), cell8Hash);
  assert.equal(readRawChunks(), 2);
  assert.match(decodeOutput(), /한글 🚀/);
  assert.deepEqual(extractSpreadsheet(cell8, { expectedFileHash: cell8Hash }), extractSpreadsheet(cell8));
  wasm.close_spreadsheet();

  const { createUntackSpreadsheet } = await import(pathToFileURL(join(folder, 'spreadsheet.mjs')));
  const observed = createExports();
  const restart = createUntackSpreadsheet(() => observed).open(settlementBytes);
  for (const record of restart.iterChunks({ pageSize: 1 })) {
    assert.deepEqual(record, firstRecord);
    break;
  }
  assert.notEqual(observed.next_spreadsheet_chunks(), 0);
  assert.deepEqual([...restart.iterChunks({ pageSize: 1 })], restart.chunks());
  restart.close();

  for (const missing of ['start_spreadsheet_chunks', 'next_spreadsheet_chunks', 'cancel_spreadsheet_chunks']) {
    const exports = { ...createExports() };
    delete exports[missing];
    const older = createUntackSpreadsheet(() => exports).open(settlementBytes);
    const iterator = older.iterChunks();
    assert.throws(() => iterator.next(), { code: 'unsupported' });
    assert.equal(older.chunks().length, 2);
    older.close();
  }
  const legacyHost = createUntackSpreadsheet(() => {
    const exports = { ...createExports() };
    delete exports.open_delimited_spreadsheet;
    delete exports.read_spreadsheet_file_hash;
    delete exports.read_spreadsheet_chunks;
    return exports;
  });
  assert.deepEqual(legacyHost(settlementBytes), projection);
  assert.throws(() => legacyHost.open(Buffer.from('a,b'), { inputFormat: 'csv' }), {
    code: 'unsupported',
  });
  const legacySnapshot = legacyHost.open(settlementBytes);
  assert.throws(() => legacySnapshot.chunks(), { code: 'unsupported' });
  assert.deepEqual(legacySnapshot.read(), projection);
  legacySnapshot.close();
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
  const pending = snapshot.iterChunks();
  try {
    const records = snapshot.chunks();
    assert.deepEqual(records.map(r => r.sheet_id), ['sheet:1', 'sheet:2']);
    checkChunkIteration(snapshot, records, projection);
    assert.ok(records.every(r => r.context_text === undefined));
    assert.deepEqual(snapshot.chunks({ excludeHidden: true }), [records[0]]);
    assert.deepEqual(snapshot.chunks({ sheetIndex: 1, excludeHidden: true }), []);
    assert.deepEqual([...snapshot.iterChunks({ excludeHidden: true, pageSize: 1000 })], [records[0]]);
    const selected = snapshot.chunks({
      sheetIndex: 1, startRow: 3, endRow: 3, startColumn: 2, endColumn: 3, withContext: true,
    });
    assert.equal(selected.length, 1);
    assert.equal(selected[0].text, '12\t16');
    assert.equal(selected[0].file_hash, settlementHash);
    assert.equal(selected[0].sheet_visibility, 'hidden');
    assert.match(selected[0].context_text, /B3:C3/);
    assert.deepEqual(selected[0].cells.map(c => [c.address, c.text_bytes]), [
      ['B3', [0, 2]], ['C3', [3, 5]],
    ]);
    assert.equal(selected[0].cells[0].formula_cache.freshness, 'unknown');
    assert.throws(() => snapshot.chunks({ sheetIndex: 2 }), { code: 'invalid_selection' });
    assert.throws(() => snapshot.chunks({ maxOutputBytes: 1 }), { code: 'output_limit' });
    for (const options of [
      { chunkBytes: 3 }, { chunkBytes: 2 ** 32 }, { maxOutputBytes: 0 }, { startRow: 1 },
      { endColumn: 1 }, { sheetIndex: 0, startColumn: 2, endColumn: 1 },
    ]) {
      assert.throws(() => snapshot.chunks(options), RangeError);
      assert.throws(() => snapshot.iterChunks(options).next(), RangeError);
    }
    for (const option of ['excludeHidden', 'includePictures', 'withContext']) {
      assert.throws(() => snapshot.chunks({ [option]: 1 }), TypeError);
      assert.throws(() => snapshot.iterChunks({ [option]: 1 }).next(), TypeError);
    }
    assert.throws(() => snapshot.read({ maxOutputBytes: 64 }), { code: 'output_limit' });
    const inventory = snapshot.read({ metadataOnly: true });
    const slots = snapshot.read({ catalogOnly: true });
    assert.equal(slots.file_hash, settlementHash);
    const identities = book => book.sheets.map(({ id, name, order, visibility }) => [id, name, order, visibility]);
    assert.deepEqual(identities(slots), identities(inventory));
    assert.ok(slots.sheets.every(sheet => !sheet.cells.length && !sheet.drawing_text.length));
    assert.throws(() => snapshot.read({ catalogOnly: 'yes' }), TypeError);
    assert.throws(() => snapshot.read({ catalogOnly: true, metadataOnly: true }), RangeError);
    assert.throws(() => snapshot.read({ catalogOnly: true, cellsOnly: true }), RangeError);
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
      [{ catalogOnly: true }, slots],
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
    assert.deepEqual(pending.next().value, records[0]);
  } finally {
    snapshot.close();
  }
  assert.throws(() => pending.next(), /closed/);
  assert.throws(() => snapshot.iterChunks().next(), /closed/);
  assert.throws(() => snapshot.read(), /closed/);
  assert.throws(() => snapshot.chunks(), /closed/);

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
  for (const file of ['untack.mjs', 'spreadsheet.mjs', 'untack_markdown.wasm', 'settlement.cell']) {
    await copyFile(join(folder, file), join(scratch, file));
  }
  const examplePath = join(scratch, 'README-example.mjs');
  for (const [, example] of examples) {
    await writeFile(examplePath, example);
    execFileSync(process.execPath, [examplePath], { cwd: scratch, stdio: 'pipe' });
  }
  await rm(join(scratch, 'spreadsheet.mjs'));
  await writeFile(examplePath, examples[0][1]);
  execFileSync(process.execPath, [examplePath], { cwd: scratch, stdio: 'pipe' });
  console.log('Verified WASI CLI, Markdown, canonical and compact extraction, limit recovery, and README examples.');
} finally {
  await rm(scratch, { recursive: true, force: true });
}
