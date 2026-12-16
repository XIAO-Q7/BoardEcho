import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { createInterface } from 'node:readline';

// Exercise the extracted bundle using its own Node runtime, not a workspace dependency.
const win = process.platform === 'win32';
const board = win ? 'bin/boardecho-board.exe' : 'bin/boardecho-board';
const child = spawn(process.execPath, ['packages/local-bridge/dist/cli.js', '--board-bin', board,
  '--workspace', 'workspace', '--no-gdb', '--no-open', '--port', '0'], { stdio: ['ignore', 'pipe', 'inherit'] });
const closed = once(child, 'exit');
const timer = setTimeout(() => child.kill('SIGKILL'), 30000);
try {
  const { value } = await createInterface({ input: child.stdout })[Symbol.asyncIterator]().next();
  assert.ok(value?.startsWith('BoardEcho Workbench: '), 'Packaged bridge did not start');
  const url = new URL(value.slice('BoardEcho Workbench: '.length));
  assert.equal(url.hostname, '127.0.0.1');
  assert.ok(url.searchParams.has('token'));
  const page = await fetch(url);
  assert.ok(page.ok);
  assert.match(await page.text(), /BoardEcho/);
  url.pathname = '/api/describe';
  const response = await fetch(url);
  assert.ok(response.ok);
  assert.equal((await response.json()).features.jit, true);
  console.log('PASS extracted bridge and native JIT capability');
} finally {
  child.kill();
  await closed;
  clearTimeout(timer);
}
