import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { once } from 'node:events';
import net from 'node:net';
import { NativeBoard } from '../packages/local-bridge/dist/native.js';
import { WasiKernelNode } from '@boardecho/protocol/node';
import { rspClient } from './rsp-client.mjs';

const bin = process.env.BOARDECHO_BOARD_BIN;
assert.ok(bin, 'Set BOARDECHO_BOARD_BIN to the release boardecho-board executable');
const board = await NativeBoard.create(bin);
const wasm = await WasiKernelNode.create();
const pair = [wasm, board];
let socket;
try {
  for (const args of [{}, { catalog: true }]) {
    assert.deepEqual(
      pair.map((engine) => engine.call('describe', args).features.jit),
      [false, true],
      'JIT capability belongs to the selected engine',
    );
  }
  const ids = [
    'f429-button-led-uart',
    'f429-st7789-dashboard',
    'u585-st7789-spi-dma',
    'esp32s3-ram-gpio-uart',
    'esp32s3-ram-st7789-bars',
  ];
  for (const id of ids) {
    const dir = 'examples/' + id + '/';
    const { target, board: circuit } = JSON.parse(await readFile(dir + 'circuit.json', 'utf8'));
    const bytes = await readFile(dir + id + '.elf', 'base64');
    const s3 = target === 'esp32s3';
    const loads = pair.map((k) =>
      k.call('load', {
        target,
        board: circuit,
        ...(s3 ? { boot_mode: 'ram_elf', elf: { base64: bytes } } : { firmware_base64: bytes }),
      }),
    );
    if (s3) {
      assert.deepEqual(
        loads.map((x) => x.execution_mode),
        ['bounded_batch', 'fast'],
      );
      for (const k of pair) k.call('input_usb_serial_attach', { attached: true });
    } else for (const k of pair) k.call('resume');
    for (const [i, budget] of (s3 ? [20000, 400000, 1180000] : [10000, 50000, 100000]).entries()) {
      if (id === 'f429-button-led-uart' && i)
        for (const k of pair) k.call('input', { kind: 'press', part: 'b1', value: i === 1 });
      const rows = pair.map((k) => {
        if (s3) {
          const report = k.call('continue', { cycles: budget });
          assert.equal(report.stop.reason, 'budget');
          return {
            report,
            cores: k.call('cores'),
            parts: k.call('parts'),
            serial: k.call('usb_serial_tx', { from: 0, limit: 64 }),
          };
        }
        const { position, executed, simulated_seconds, pc, parts, uart_tx } = k.call('step_slice', {
          instructions: budget,
        });
        return { position, executed, simulated_seconds, pc, parts, uart_tx };
      });
      assert.deepEqual(rows[1], rows[0], `${id}: checkpoint ${i}`);
      if (circuit.parts.some((p) => p.id === 'lcd')) assert.deepEqual(board.frame('lcd'), wasm.frame('lcd'));
    }
    console.log('PASS', id, 'three matching checkpoints');
  }
  const bridge = await board.startGdbTcpServer(0);
  socket = net.connect(bridge.port, '127.0.0.1');
  await once(socket, 'connect');
  const { take, packet, reply } = rspClient(socket);
  async function send(cmd) {
    socket.write(packet(cmd));
    assert.equal(String(await take(1)), '+');
    const result = await reply();
    socket.write('+');
    return result;
  }
  assert.equal(await send('qfThreadInfo'), 'm1,2');
  assert.match(await send('g'), /^[0-9a-f]+$/);
  assert.match(await send('s'), /^T05/);
  assert.equal(await send('D'), 'OK');
  console.log('PASS native S3 GDB threads, registers, step and detach');
} finally {
  socket?.destroy();
  await Promise.all(pair.map((k) => k.dispose()));
}
