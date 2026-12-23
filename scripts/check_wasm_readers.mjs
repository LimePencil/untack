import assert from 'node:assert/strict';
import { copyFile, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { brotliCompressSync } from 'node:zlib';

const [, , directory] = process.argv;
if (!directory) throw new Error('Usage: node scripts/check_wasm_readers.mjs <release dir>');

const release = resolve(directory);
const scratch = await mkdtemp(join(tmpdir(), 'untack-wasm-readers-'));
const general = 'untack_markdown.wasm';
const binary = 'untack_binary.wasm';
const xml = 'untack_xml.wasm';

async function ledger(name) {
  const bytes = await readFile(new URL(`../fixtures/hancell/ledger-${name}.cell`, import.meta.url));
  return Buffer.concat([Buffer.from([0]), bytes]).subarray(1);
}

function missing(name) {
  return { code: 'ENOENT', path: join(scratch, name + '.br') };
}

try {
  for (const name of ['untack.mjs', 'spreadsheet.mjs']) {
    await copyFile(new URL(`../crates/untack-wasm/${name}`, import.meta.url), join(scratch, name));
  }
  const { loadUntack, loadUntackWorkbook, loadUntackSpreadsheet } = await import(
    pathToFileURL(join(scratch, 'untack.mjs'))
  );
  const loaders = [loadUntack, loadUntackWorkbook, loadUntackSpreadsheet];
  const loadAll = options => Promise.all(loaders.map(load => load(options)));
  const [native, ooxml] = await Promise.all([ledger('native'), ledger('ooxml')]);
  const spreadsheetML = Buffer.from(`\uFEFF \n<Workbook xmlns="urn:schemas-microsoft-com:office:spreadsheet"
    xmlns:ss="urn:schemas-microsoft-com:office:spreadsheet">
    <Worksheet ss:Name="Sheet"><Table><Row><Cell><Data ss:Type="String">Reader test</Data></Cell></Row></Table></Worksheet>
  </Workbook>`);

  await copyFile(join(release, general), join(scratch, general));
  const defaults = await loadAll();
  for (const load of loaders) {
    await assert.rejects(load({ input: native }), missing(binary));
    await assert.rejects(load({ input: ooxml }), missing(xml));
    await assert.rejects(load({ input: 'ledger.cell' }), TypeError);
  }
  await assert.rejects(loadUntack({ input: Uint8Array.of(0x09, 0x04) }), missing(binary));
  await assert.rejects(loadUntack({ input: Uint8Array.of(0x09, 0x08, 0, 0, 0, 6) }), missing(binary));
  await assert.rejects(loadUntack({ input: Uint8Array.of(0x09, 0x08, 0, 0x80, 0, 6) }), missing(xml));
  await assert.rejects(loadUntack({ input: spreadsheetML }), missing(xml));

  await rm(join(scratch, general));
  await copyFile(join(release, binary), join(scratch, binary));
  const binaryReaders = await loadAll({ input: native });
  for (const [index, reader] of binaryReaders.entries()) {
    assert.deepEqual(reader(native), defaults[index](native));
    assert.throws(() => reader(ooxml), /unsupported format/);
  }

  const xmlPath = join(scratch, xml);
  await writeFile(xmlPath + '.br', brotliCompressSync(await readFile(join(release, xml))));
  await writeFile(xmlPath, 'invalid wasm');
  await assert.rejects(loadUntack({ input: ooxml }), WebAssembly.CompileError);
  await rm(xmlPath);
  const xmlReaders = await loadAll({ input: ooxml });
  await rm(xmlPath + '.br');
  await rm(join(scratch, binary));

  for (const [index, reader] of xmlReaders.entries()) {
    assert.deepEqual(reader(ooxml), defaults[index](ooxml));
    assert.throws(() => reader(native), /unsupported format/);
  }
  const xmlSpreadsheet = await loadUntackSpreadsheet({ input: spreadsheetML });
  assert.deepEqual(xmlSpreadsheet(spreadsheetML), defaults[2](spreadsheetML));
  const snapshot = xmlSpreadsheet.open(spreadsheetML);
  try {
    assert.deepEqual(snapshot.read(), defaults[2](spreadsheetML));
  } finally {
    snapshot.close();
  }
  assert.deepEqual((await loadUntackWorkbook({ input: native }))(native), defaults[1](native));
  console.log('Verified optional WASM readers, retry, Brotli loading, and output parity.');
} finally {
  await rm(scratch, { recursive: true, force: true });
}
