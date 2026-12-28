import { NativeBoard } from '../../packages/local-bridge/dist/native.js';
import { WasiKernelNode } from '@boardecho/protocol/node';
import { readFile } from 'node:fs/promises';
import assert from 'node:assert/strict';
const path = 'examples/u585-st7789-spi-dma/';
const { target, board } = JSON.parse(await readFile(path + 'circuit.json', 'utf8'));
const firmware_base64 = await readFile(path + 'u585-st7789-spi-dma.elf', 'base64');
const native = await NativeBoard.create('target/release/boardecho-board');
const wasi = await WasiKernelNode.create();
const pair = [native, wasi];
try {
  for (const k of pair) {
    k.call('load', { target, board, firmware_base64 });
    k.call('resume');
  }
  let state;
  for (let end = 100000; end <= 4000000; end += 100000) {
    const rows = pair.map((k) => {
      let s = k.call('state');
      for (let i = 0; s.position < end && i < 200; i++)
        s = k.call('step_slice', { instructions: 50000, positions: end - s.position });
      assert.equal(s.position, end);
      return {
        position: s.position,
        pc: s.pc,
        executed: s.executed,
        pixels: s.parts.lcd.view.pixels,
        parts: s.parts,
        uart: s.uart_tx,
      };
    });
    assert.deepEqual(rows[0], rows[1]);
    state = rows[0];
    console.log(end, state.pc, state.pixels);
    if (state.pixels >= 96 * 64) break;
  }
  assert(state.pixels >= 96 * 64);
  const a = native.frame('lcd'),
    b = wasi.frame('lcd');
  assert(a && b);
  assert.deepEqual(a, b);
  console.log('PASS U585 original SPI/GPDMA full frame and parts');
} finally {
  await Promise.all(pair.map((k) => k.dispose()));
}
