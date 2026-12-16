// Default WASI vs instruction-at-a-time oracle. All input positions are absolute
// instruction boundaries; do not round them to multiples of the loop length.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { WasiKernelNode } from '@boardecho/protocol/node';

for (const [id, period, key, led] of [
  ['f429', 10, 'b1', 'ld1'],
  ['u585', 6, 'key', 'led'],
]) {
  const root = `packages/web-app/public/samples/${id}-button-led-uart`;
  const { board, target } = JSON.parse(await readFile(root + '.circuit.json', 'utf8'));
  const firmware_base64 = await readFile(root + '.elf', 'base64');
  const run = async (single_step_mode) => {
    const k = await WasiKernelNode.create(process.env.TEST_VENDOR);
    try {
      k.call('load', { target, board, firmware_base64, single_step_mode });
      const records = [];
      const step = (instructions, interactive = false) => {
        const s = k.call('step_slice', { instructions, interactive });
        assert.equal(s.state, 'Running');
        const regs = k.call('inspect', { kind: 'registers' });
        const ram = k.call('inspect', { kind: 'ram', addr: '0x20000000', len: 16 });
        records.push({ s, regs, ram });
        return s;
      };
      let s = step(20000);
      const press = (value) => {
        const receipt = k.call('input', { kind: 'press', part: key, value });
        assert.equal(receipt.accepted_position, s.position);
      };
      for (let i = 0; i < period; i++) {
        const n = 4096 + ((i - ((s.position + 4096) % period) + period) % period);
        s = step(n);
        assert.equal(s.position % period, i);
        press(true);
        s = step(30 + i);
        assert.equal(s.parts[led].view.on, true);
        press(false);
        s = step(33);
        assert.equal(s.parts[led].view.on, false);
      }
      s = step(12000);
      const pos = s.position;
      press(true);
      if (!single_step_mode) {
        const last = step(100000, true);
        assert(last.position > pos && last.position - pos < 100000, 'busy path did not yield');
        records.pop();
      }
      return records;
    } finally {
      await k.dispose();
    }
  };
  const oracle = await run(true);
  const fast = await run(false);
  assert.deepEqual(fast, oracle);
  console.log(id, 'GPIO snapshots including diagnostics and RAM:', fast.length, 'matched');
}
