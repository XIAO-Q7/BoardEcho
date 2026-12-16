import { readFile } from 'node:fs/promises';
import assert from 'node:assert/strict';
import { WasiKernelNode } from '@boardecho/protocol/node';
import { NativeBoard } from '../packages/local-bridge/dist/native.js';

async function image(id) {
  const dir = `examples/${id}/`;
  const { target, board } = JSON.parse(await readFile(dir + 'circuit.json', 'utf8'));
  const base64 = await readFile(dir + id + '.elf', 'base64');
  return {
    target,
    board,
    ...(target === 'esp32s3' ? { boot_mode: 'ram_elf', elf: { base64 } } : { firmware_base64: base64 }),
  };
}
async function capture(k) {
  const request = await image('f429-button-led-uart');
  k.call('load', request);
  const before = k.call('state');
  const params = { pins: ['gpioc.13', 'gpiob.0'], uart: true };
  const initial = k.call('inspect', { kind: 'pin_levels', pins: params.pins });
  const start = k.call('signals_start', params);
  assert.deepEqual(
    start.events.map((e) => e.channel),
    params.pins,
  );
  assert.equal(start.position, before.position);
  assert.deepEqual(
    start.events.map((e) => e.value),
    params.pins.map((p) => initial[p]),
  );
  k.call('resume');
  const rows = [];
  for (const value of [false, true, false]) {
    k.call('input', { kind: 'press', part: 'b1', value });
    rows.push(k.call('step_slice', { instructions: 12000 }));
  }
  const batch = k.call('signals_read');
  assert.equal(batch.dropped, 0);
  assert.equal(batch.position, rows.at(-1).position);
  assert.equal(k.call('signals_read').events.length, 0);
  const pins = batch.events.filter((e) => e.kind === 'pin');
  assert.deepEqual(
    pins.filter((e) => e.channel === 'gpiob.0').map((e) => e.position),
    rows.map((s) => s.parts.ld1.view.last_change),
  );
  assert.ok(pins.every((e) => params.pins.includes(e.channel)));
  for (const pin of params.pins)
    assert.deepEqual(
      pins
        .filter((e) => e.channel === pin)
        .slice(-2)
        .map((e) => e.value),
      ['high', 'low'],
    );
  const tx = batch.events.filter((e) => e.kind === 'uart_tx').map((e) => e.value);
  assert.deepEqual(
    tx,
    rows.flatMap((s) => s.uart_tx.flatMap((x) => [...Buffer.from(x.hex, 'hex')])),
  );
  assert.ok(tx.length);
  assert.ok(
    batch.events.every((e, i, a) => !i || (e.position >= a[i - 1].position && e.seconds >= a[i - 1].seconds)),
  );
  k.call('signals_stop');
  assert.throws(() => k.call('signals_read'));
  console.log('F429', pins.length, 'edges', tx.length, 'UART bytes', batch.position);
  return batch;
}
async function pads(k) {
  const args = await image('esp32s3-ram-gpio-uart');
  k.call('load', args);
  const params = { pins: ['gpio.4', 'gpio.5'], uart: true };
  const start = k.call('signals_start', params);
  assert.equal(start.events[0].value, 'low');
  k.call('continue', { cycles: 30000 });
  const batch = k.call('signals_read');
  assert.ok(batch.events.some((e) => e.kind === 'pin' && e.channel === 'gpio.5' && e.value === 'low'));
  assert.equal(batch.dropped, 0);
  k.call('signals_stop');
  console.log('S3', batch.events.slice(0, 2));
  return batch;
}
const wasm = await WasiKernelNode.create(process.env.TEST_VENDOR);
try {
  const result = [await capture(wasm), await pads(wasm)];
  if (process.env.BOARDECHO_BOARD_BIN) {
    const native = await NativeBoard.create(process.env.BOARDECHO_BOARD_BIN);
    try {
      assert.deepEqual([await capture(native), await pads(native)], result);
    } finally {
      await native.dispose();
    }
  }
} finally {
  await wasm.dispose();
}
