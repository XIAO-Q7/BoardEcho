import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createInterface } from 'node:readline';
import { once } from 'node:events';
import { mkdtemp, readdir, rm } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { tmpdir } from 'node:os';

const tmp = await mkdtemp(join(tmpdir(), 'boardecho-mcp-test-'));
const child = spawn(process.execPath, [resolve('tools/mcp.mjs')], {
  cwd: tmp,
  env: { ...process.env, TMPDIR: tmp },
});
const exit = once(child, 'exit');
let stderr = '';
child.stderr.on('data', (b) => (stderr += b));
const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
let next = 0;
function send(method, params = {}, id) {
  child.stdin.write(JSON.stringify({ jsonrpc: '2.0', method, params, id }) + '\n');
}
async function receive(id) {
  const line = await lines.next();
  assert(!line.done, `MCP server closed: ${stderr.slice(0, 260)}`);
  const msg = JSON.parse(line.value);
  assert.equal(msg.id, id);
  assert.equal(msg.jsonrpc, '2.0');
  return msg;
}
async function rpc(method, params) {
  const id = ++next;
  send(method, params, id);
  const msg = await receive(id);
  assert(!msg.error, JSON.stringify(msg.error));
  return msg.result;
}
async function call(name, args = {}, error = false) {
  const result = await rpc('tools/call', { name, arguments: args });
  assert.equal(result.isError, error, JSON.stringify(result).slice(0, 400));
  assert.deepEqual(JSON.parse(result.content[0].text), result.structuredContent);
  return result.structuredContent;
}
const watchdog = setTimeout(() => child.kill('SIGKILL'), 30000);
try {
  const init = await rpc('initialize', {
    protocolVersion: '2025-11-25',
    clientInfo: { name: 'smoke', version: '1' },
    capabilities: {},
  });
  assert.equal(init.protocolVersion, '2025-11-25');
  assert(init.capabilities.tools);
  send('notifications/initialized');
  const list = await rpc('tools/list');
  assert(list.tools.some((t) => t.name === 'boardecho_run'));
  const { projects } = await call('boardecho_list_projects');
  assert(projects.some((p) => p.id === 'button'));
  const desc = await call('boardecho_describe', { project: 'button' });
  assert.equal(desc.plan.target, 'stm32f429zi');
  assert(!JSON.stringify(desc).includes('.elf'));
  console.log('PASS stdio handshake, discovery, catalog and pinned case');
  const ok = await call('boardecho_run', { project: 'button' });
  assert.equal(ok.status, 'passed');
  assert.equal(ok.firmwareSha256, desc.plan.firmwareSha256);
  const report = (section, options = {}) =>
    call('boardecho_evidence', { runId: ok.runId, section, ...options });
  const first = await report('events', { channel: 'gpiob.0', limit: 2 });
  assert.deepEqual(
    first.items.map((e) => e.position),
    [13, 12011],
  );
  assert.equal(first.next, 2);
  assert.deepEqual(
    (await report('events', { channel: 'gpiob.0', offset: first.next })).items.map((e) => e.position),
    [24005],
  );
  assert.deepEqual(
    (await report('inputs')).items.map((x) => x.position),
    [12000, 24000],
  );
  const rerun = await call('boardecho_rerun', { runId: ok.runId });
  assert.equal(rerun.matches, true);
  assert.equal(rerun.digest, ok.digest);
  assert.notEqual(rerun.runId, ok.runId);
  const negative = await call('boardecho_run', { project: 'noop' });
  assert.equal(negative.status, 'failed');
  assert.equal(negative.failure.step, 5);
  const timeout = await call('boardecho_run', {
    project: 'button',
    steps: [{ ...desc.plan.steps[0], until: 363 }],
  });
  assert.equal(timeout.failure.code, 'timeout');
  await call('boardecho_run', { project: 'noop', steps: desc.plan.steps }, true);
  await call('boardecho_run', { project: 'button', steps: [] }, true);
  await call('boardecho_run', { project: 'button', firmware: 'not-authorized.elf' }, true);
  await call('boardecho_evidence', { runId: ok.runId, section: 'events', limit: 0 }, true);
  const u = await call('boardecho_run', { project: 'u585' });
  assert.equal(u.status, 'passed');
  await call('boardecho_rerun', { runId: ok.runId }, true);
  console.log('PASS execution, evidence pages, rerun, failures, restrictions and eviction');
  const slow = {
    project: 'button',
    steps: [
      { op: 'atUs', us: 100000, until: 2000000 },
      { op: 'register', name: 'primask', equals: 0 },
    ],
  };
  send('tools/call', { name: 'boardecho_run', arguments: slow }, 'cancel-me');
  assert.deepEqual(await rpc('ping'), {});
  await call('boardecho_run', { project: 'button' }, true);
  send('notifications/cancelled', { requestId: 'cancel-me' });
  assert.deepEqual(await rpc('ping'), {});
  console.log('PASS responsive while busy, cancellation and shutdown');
} finally {
  child.stdin.end();
  const [code] = await exit;
  clearTimeout(watchdog);
  const leftovers = await readdir(tmp);
  await rm(tmp, { recursive: true, force: true });
  assert.equal(code, 0, stderr.slice(0, 240));
  assert.deepEqual(leftovers, []);
}
