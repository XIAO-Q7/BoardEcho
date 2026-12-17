import assert from 'node:assert/strict';
import { readFile, readdir } from 'node:fs/promises';
import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { WasiKernelNode } from '@boardecho/protocol/node';
import { checkIcicleFixedToFP, exerciseBoardEchoFixedToFP } from './arm-fixed-to-fp.mjs';

await checkIcicleFixedToFP();
const web = 'packages/web-app/dist';
const engine = 'vendor/kernel';
const manifest = JSON.parse(await readFile(`${engine}/kernel-manifest.json`, 'utf8'));
if (existsSync('.git') && !execFileSync('git', ['status', '--porcelain', '-uall']).length) {
  assert.equal(manifest.commit, execFileSync('git', ['rev-parse', 'HEAD'], { encoding: 'utf8' }).trim());
}
const kernel = await WasiKernelNode.create();
try {
  const { features, kernel_version } = kernel.call('describe', { catalog: true });
  assert.equal(kernel_version, JSON.parse(await readFile('package.json', 'utf8')).version);
  assert.equal(manifest.product_version, kernel_version);
  assert.equal(features.jit, false);
  assert.deepEqual(features, manifest.features);
  const lock = JSON.parse(await readFile('tools/dependencies.lock.json')).dependencies.find(d => d.xtensa_manifest_sha256);
  for (const file of ['processors.json', 'esp32s3-processors.json']) {
    const sources = JSON.parse(await readFile(`${engine}/${file}`));
    const prefix = file === 'processors.json' ? 'Ghidra/Processors/ARM/' : 'Ghidra/Processors/xtensa/';
    for (const [path, meta] of Object.entries(lock.patched_files)) {
      if (!path.startsWith(prefix) || meta.upstream_sha256 === meta.sha256) continue;
      const bytes = Buffer.from(sources[path.slice('Ghidra/'.length)], 'base64');
      assert.ok(bytes.toString().startsWith('# Modified by BoardEcho'), `Missing modification notice: ${path}`);
      assert.equal(createHash('sha256').update(bytes).digest('hex'), meta.sha256);
    }
  }
  for (const f of ['core.wasm', 'processors.json', 'esp32s3-processors.json']) {
    const data = await readFile(`${engine}/${f}`);
    assert.equal(createHash('sha256').update(data).digest('hex'), manifest.files[f].sha256);
    for (const dist of [web, 'packages/vscode-ext/dist']) {
      assert.ok((await readFile(`${dist}/kernel/${f}`)).equals(data), `Unexpected engine in ${dist}/${f}`);
    }
  }
  assert.ok(
    !(await readFile(`${engine}/core.wasm`)).includes(await readFile('tools/dependencies.lock.json')),
  );
  const samples = await readdir(`${web}/samples`);
  const demos = samples.filter((s) => s.endsWith('.elf'));
  assert.equal(demos.length, 13);
  for (const name of demos) {
    const id = name.slice(0, -4);
    const bytes = await readFile(`${web}/samples/${name}`);
    assert.ok(bytes.equals(await readFile(`examples/${id}/${name}`)), `Stale example: ${id}`);
    const { target, board } = JSON.parse(await readFile(`${web}/samples/${id}.circuit.json`, 'utf8'));
    const config = JSON.parse(await readFile(`examples/${id}/boardecho.json`, 'utf8'));
    assert.equal(config.board, target);
    assert.equal(config.firmwarePath, name);
    const base64 = bytes.toString('base64');
    const options =
      target === 'esp32s3' ? { boot_mode: 'ram_download', elf: { base64 } } : { firmware_base64: base64 };
    const use_reference_board = board.use_reference_board ?? true;
    assert.equal(kernel.call('load', { target, board, use_reference_board, ...options }).target, target, id);
  }
  const extra = JSON.parse(await readFile(`${web}/samples/f429-switch.circuit.json`, 'utf8'));
  assert.equal(kernel.call('validate_board', extra).ok, true);
  exerciseBoardEchoFixedToFP(kernel);
  assert.match(await readFile(`${web}/notices/FreeRTOS-NOTICE.md`, 'utf8'), /Amazon\.com/);
  const sampleNotice = await readFile(`${web}/notices/FreeRTOS-NOTICE.md`, 'utf8');
  for (const year of [2025, 2026]) assert.ok(sampleNotice.includes(`Copyright ${year} Arm Limited`));
  for (const name of ['Rust-stdlib.html.txt', 'Rust-runtime.txt', 'WASI-runtime.txt', 'ARM-certification.manifest']) {
    const text = await readFile(`${engine}/notices/${name}`);
    assert.ok(text.length > 0);
    for (const dist of [web, 'packages/vscode-ext/dist']) {
      assert.deepEqual(await readFile(`${dist}/kernel/notices/${name}`), text);
    }
  }
  for (const notice of ['WASI-shim-APACHE', 'WASI-shim-MIT']) {
    const data = await readFile(`${web}/notices/${notice}`);
    assert.ok((await readFile(`packages/vscode-ext/dist/notices/${notice}`)).equals(data));
  }
  console.log(
    `PASS bundle: engine provenance, web/extension parity, ${demos.length} demo loads, switch, FixedToFP and notices`,
  );
} finally {
  await kernel.dispose();
}
