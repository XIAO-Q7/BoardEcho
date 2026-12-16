import assert from 'node:assert/strict';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { existsSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { Workspace } from '@boardecho/protocol/workspace';
import { WasiKernelNode } from '@boardecho/protocol/node';

const kernel = await WasiKernelNode.create();
const root = await mkdtemp(join(tmpdir(), 'boardecho-workspace-'));
const project = new Workspace(root, kernel);
try {
  const legacy = 'twinbench.json';
  const modern = 'boardecho.json';
  const defaults = project.config();
  assert.equal(project.circuitPath(), 'boardecho.circuit.json');
  for (const name of [legacy, modern, '.twinbench/layout.json', '.boardecho/layout.json']) {
    assert.throws(() => project.circuitPath({ ...defaults, circuitPath: name }), /distinct/);
  }
  await writeFile(join(root, legacy), JSON.stringify({ ...defaults, board: 'stm32u585ci' }));
  assert.equal(project.config().board, 'stm32u585ci');
  project.saveConfig({ ...project.config(), autoReload: false });
  assert.equal(project.config().autoReload, false);
  assert.equal(existsSync(join(root, modern)), false);
  const oldBytes = await readFile(join(root, legacy));
  const layout = { key: { x: 30, y: 42 } };
  project.saveCircuit('stm32u585ci', {}, layout);
  assert.deepEqual(project.layout(), layout);
  assert.equal(project.circuitPath(), 'twinbench.circuit.json');
  await writeFile(join(root, modern), JSON.stringify(defaults));
  assert.equal(project.config().board, 'stm32f429zi');
  assert.equal(project.circuitPath(), 'boardecho.circuit.json');
  assert.deepEqual(project.layout(), {});
  project.saveConfig(defaults);
  project.saveCircuit(defaults.board, {}, {});
  assert.equal(existsSync(join(root, '.boardecho/layout.json')), true);
  assert.deepEqual(await readFile(join(root, legacy)), oldBytes);
  assert.deepEqual(JSON.parse(await readFile(join(root, '.twinbench/layout.json'), 'utf8')), layout);
  const extension = JSON.parse(await readFile('packages/vscode-ext/package.json', 'utf8'));
  assert.equal(extension.publisher, 'boardecho');
  for (const { command } of extension.contributes.commands) assert.match(command, /^boardecho\./);
  console.log('PASS new and legacy workspaces, layouts, reserved paths and extension branding');
} finally {
  await kernel.dispose();
  await rm(root, { recursive: true, force: true });
}
