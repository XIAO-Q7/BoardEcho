import { readFile } from 'node:fs/promises';
import assert from 'node:assert/strict';
import { WasiKernelNode } from '@boardecho/protocol/node';
import { NativeBoard } from '../packages/local-bridge/dist/native.js';

async function exercise(core) {
  const call = (op, q = {}) => core.call(op, q);
  const rx = (q) => call('input', { kind: 'uart_rx', component: 'usart1', timing: 'frame', ...q });
  const trace = () => call('transcript_export');
  const run = (end) => {
    let s = call('state');
    while (s.position < end) {
      const t = call('step_slice', { instructions: 20000, positions: end - s.position });
      assert(t.position > s.position && t.position <= end);
      s = t;
    }
    return s;
  };
  const observed = [];
  for (const [id, target] of [
    ['f429', 'stm32f429zi'],
    ['u585', 'stm32u585ci'],
  ]) {
    const image = await readFile(`packages/web-app/public/samples/${id}-button-led-uart.elf`);
    const load = () =>
      call('load', { target, firmware_base64: image.toString('base64'), use_reference_board: true });
    const { generation } = load();
    call('resume');
    run(12000);
    call('pause');
    call('signals_start', { pins: [], uart: true });
    const r = rx({ text: 'A' });
    rx({ hex: '00 ff' });
    rx({ text: 'é' });
    assert.equal(call('state').position, 12000);
    const bundle = trace();
    const pos = bundle.inputs.map((e) => e.position);
    assert.deepEqual(
      pos,
      [12160, 12320, 12480, 12640, 12800],
      'whole frames, independent of packet boundaries',
    );
    assert.equal(r.accepted_position, 12160);
    assert.deepEqual(
      bundle.inputs.map((e) => e.event.byte),
      [65, 0, 255, 195, 169],
    );
    assert.throws(() => rx({ hex: '0' }));
    assert.throws(() => rx({ text: 'x', timing: 'typo' }));
    assert.throws(() => rx({ text: 'x'.repeat(4097) }));
    assert.deepEqual(trace(), bundle);
    call('resume');
    run(12159);
    assert.equal(call('signals_read').events.filter((e) => e.kind === 'uart_rx').length, 0);
    run(12161);
    const first = call('signals_read').events.filter((e) => e.kind === 'uart_rx');
    assert.deepEqual(
      first.map((e) => e.position),
      pos.slice(0, 1),
    );
    run(13000);
    call('pause');
    const rest = call('signals_read').events.filter((e) => e.kind === 'uart_rx');
    call('signals_stop');
    assert.deepEqual(
      rest.map((e) => e.position),
      pos.slice(1),
    );
    const port = () =>
      call('inspect', { kind: 'uart_status', generation: call('state').generation }).ports.find(
        (p) => p.component === 'usart1',
      );
    const u = port();
    assert.equal(u.rx, 1);
    assert.equal(u.overruns, 4, 'unserviced hardware still overruns');
    assert.deepEqual(trace(), bundle);
    call('transcript_load', { bundle });
    call('signals_start', { pins: [], uart: true });
    call('resume');
    run(13000);
    call('pause');
    const events = call('signals_read').events.filter((e) => e.kind === 'uart_rx');
    call('signals_stop');
    assert.deepEqual(events, [...first, ...rest]);
    assert.deepEqual(port(), u);
    rx({ text: 'old' });
    call('reset');
    assert.equal(trace().inputs.length, 0);
    assert.throws(() => rx({ text: 'x' }));
    call('resume');
    run(15000);
    assert.equal(port().rx, 0);
    assert.throws(() => rx({ text: 'x', generation }));
    rx({ text: 'AB', timing: 'burst' });
    run(15200);
    assert.deepEqual(
      trace().inputs.map((e) => e.position),
      [15000, 15000],
    );
    assert.equal(port().overruns, 1);
    call('pause');
    observed.push({ events, u });
  }
  return observed;
}
const wasm = await WasiKernelNode.create(process.env.MONITOR_KERNEL);
try {
  const base = await exercise(wasm);
  if (process.env.BOARDECHO_BOARD_BIN) {
    const native = await NativeBoard.create(process.env.BOARDECHO_BOARD_BIN);
    try {
      assert.deepEqual(await exercise(native), base);
    } finally {
      await native.dispose();
    }
  }
  console.log('PASS: UART frame deadlines, append, UTF-8, hex, overflow, reset and replay');
} finally {
  await wasm.dispose();
}
