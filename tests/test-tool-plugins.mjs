import { test } from 'node:test';
import assert from 'node:assert/strict';
import * as sdk from '@boardecho/protocol';
const tool = (id, activate, sdk = 1) => ({ id, title: id, version: '1.0.0', sdk, activate });
function fixture() {
  const hooks = new Set(),
    errors = [];
  const host = {
    onState(fn) {
      hooks.add(fn);
      return () => hooks.delete(fn);
    },
  };
  assert.equal(typeof sdk.PluginRegistry, 'function', 'Workbench plugin runtime is public');
  const reg = new sdk.PluginRegistry({
    host,
    view: () => ({}),
    open: () => {},
    error: (e) => errors.push(String(e)),
  });
  return { reg, hooks, errors };
}
test('plugins exchange commands; disabling tears down panel and plugin scopes exactly once', async () => {
  const { reg, hooks, errors } = fixture();
  let old, client;
  const log = [];
  reg.install(
    tool('viewer', (ctx) => {
      ctx.host.onState(() => log.push('changed'));
      ctx.panel({
        id: 'insight',
        slot: 'inspect',
        title: 'Inspect',
        mount(root, c) {
          old = c;
          c.host.onState(() => {});
          c.command('memory.open', (n) => n + 1);
          return () => log.push('unmounted');
        },
      });
      return () => log.push('disabled');
    }),
  );
  reg.install(
    tool('map', (ctx) => {
      client = ctx;
    }),
  );
  const stop = reg.mount(reg.panels[0], {});
  assert.equal(typeof reg.call, 'function', 'the shell must use the public plugin command path');
  assert.equal(reg.has('memory.open'), true);
  assert.equal(await reg.call('memory.open', 2), 3);
  assert.equal(await client.call('memory.open', 7), 8);
  assert.equal(hooks.size, 2);
  reg.disable('viewer');
  stop();
  reg.disable('viewer');
  assert.equal(hooks.size, 0);
  assert.deepEqual(log, ['unmounted', 'disabled']);
  assert.equal(old.signal.aborted, true);
  assert.equal(client.has('memory.open'), false);
  assert.equal(reg.has('memory.open'), false);
  await assert.rejects(reg.call('memory.open'), /unavailable/);
  assert.throws(() => old.command('late', () => {}), /disposed/);
  await assert.rejects(client.call('memory.open'), /unavailable/);
  reg.enable('viewer');
  assert.equal(reg.panels.length, 1);
  reg.remove('viewer');
  assert.equal(hooks.size, 0);
  assert.equal(reg.panels.length, 0);
  assert.deepEqual(errors, []);
  reg.dispose();
  assert.equal(client.signal.aborted, true);
});
test('SDK negotiation and rollback leave existing owners intact', async () => {
  const { reg, hooks, errors } = fixture();
  let client,
    activated = 0;
  assert.throws(
    () =>
      reg.install(
        tool(
          'bad',
          () => {
            activated++;
          },
          2,
        ),
      ),
    /SDK/,
  );
  assert.equal(activated, 0);
  reg.install(
    tool('one', (ctx) => {
      client = ctx;
      ctx.command('get', () => 42);
    }),
  );
  assert.throws(() => reg.install(tool('one', () => {})), /Duplicate/);
  assert.throws(
    () =>
      reg.install(
        tool('two', (ctx) => {
          ctx.host.onState(() => {});
          ctx.panel({ id: 'broken', title: 'Test', slot: 'dock', mount() {} });
          ctx.onDispose(() => {
            throw Error('bad cleanup');
          });
          ctx.command('get', () => 666);
        }),
      ),
    /Duplicate/,
  );
  assert.equal(await client.call('get'), 42);
  assert.equal(hooks.size, 0);
  assert.equal(reg.panels.length, 0);
  assert.equal(reg.plugins.length, 1);
  assert.match(errors[0], /bad cleanup/);
  reg.install(
    tool('fault', (ctx) => {
      ctx.panel({
        id: 'a',
        title: 'Test',
        slot: 'dock',
        mount(_root, c) {
          c.host.onState(() => {});
          c.command('temp', () => 1);
          throw Error('bad panel');
        },
      });
    }),
  );
  assert.throws(() => reg.mount(reg.panels[0], {}), /bad panel/);
  assert.equal(hooks.size, 0);
  assert.equal(client.has('temp'), false);
});
test('re-enabling the same code does not accept a previous invocation', async () => {
  const { reg } = fixture();
  let client, release;
  const work = () =>
    new Promise((resolve) => {
      release = resolve;
    });
  reg.install(
    tool('viewer', (ctx) => {
      ctx.command('read', work);
    }),
  );
  reg.install(
    tool('client', (ctx) => {
      client = ctx;
    }),
  );
  const reading = client.call('read');
  reg.disable('viewer');
  reg.enable('viewer');
  release(5);
  await assert.rejects(reading, /changed/);
});
