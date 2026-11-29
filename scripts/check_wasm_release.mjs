import assert from 'node:assert/strict';
import { mkdtemp, open, readdir, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { WASI } from 'node:wasi';

const [, , directory, version] = process.argv;
const folder = resolve(directory);
const binary = await WebAssembly.compile(await readFile(join(folder, 'untack.wasm')));
const scratch = await mkdtemp(join(tmpdir(), 'untack-wasm-release-'));

async function cli(args) {
  const path = join(scratch, 'stdout');
  const errorPath = join(scratch, 'stderr');
  const stdout = await open(path, 'w');
  const stderr = await open(errorPath, 'w');
  let status;
  try {
    const wasi = new WASI({
      version: 'preview1',
      args: ['untack', ...args],
      preopens: { '/workbooks': folder, '/output': scratch },
      stdout: stdout.fd,
      stderr: stderr.fd,
      returnOnExit: true,
    });
    const instance = await WebAssembly.instantiate(binary, wasi.getImportObject());
    status = wasi.start(instance);
  } finally {
    await stdout.close();
    await stderr.close();
  }
  return {
    status,
    stdout: await readFile(path, 'utf8'),
    stderr: await readFile(errorPath, 'utf8'),
  };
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

  const { loadUntack } = await import(pathToFileURL(join(folder, 'untack.mjs')));
  const exportMarkdown = await loadUntack();
  const settlementBytes = await readFile(join(folder, 'settlement.cell'));
  assert.deepEqual(exportMarkdown(settlementBytes), {
    markdown: settlement.stdout,
    extractionStatus: 'complete_for_supported_scope',
  });

  const cell8 = await readFile(new URL('../fixtures/hancell/drawings-native.cell', import.meta.url));
  const partial = exportMarkdown(cell8);
  assert.equal(partial.extractionStatus, 'partial');
  assert.match(partial.markdown, /Ordinary worksheet value/);
  assert.match(partial.markdown, /한글 🚀/);
  assert.throws(() => exportMarkdown('settlement.cell'), TypeError);
  assert.throws(() => exportMarkdown(Buffer.from('invalid workbook')), Error);
  assert.equal(exportMarkdown(settlementBytes).markdown, settlement.stdout);
  console.log('Verified WASI CLI version and file export, Cell8 partial output, and error recovery.');
} finally {
  await rm(scratch, { recursive: true, force: true });
}
