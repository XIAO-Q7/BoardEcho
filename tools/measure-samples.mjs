import { WasiKernelNode } from '@boardecho/protocol/node';
import { readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { createHash } from 'node:crypto';

const root = 'packages/web-app/public/samples/';
const out = {};
const digest = (path) => createHash('sha256').update(readFileSync(path)).digest('hex');
const engine = digest('vendor/kernel/core.wasm');
for (const f of readdirSync(root)
  .filter((x) => x.endsWith('.elf'))
  .sort()) {
  const c = await WasiKernelNode.create();
  try {
    const { target, board } = JSON.parse(readFileSync(root + f.replace(/\.elf$/, '.circuit.json')));
    const elf = readFileSync(root + f),
      base64 = elf.toString('base64'),
      s3 = target === 'esp32s3';
    c.call('load', {
      target,
      board,
      use_reference_board: board.use_reference_board ?? true,
      ...(s3 ? { boot_mode: 'ram_download', elf: { base64 } } : { firmware_base64: base64 }),
    });
    const d = {
      target,
      engine,
      wiring: digest(root + f.replace(/\.elf$/, '.circuit.json')),
      sha256: createHash('sha256').update(elf).digest('hex'),
      version: c.call('describe', { catalog: true }).kernel_version,
    };
    let s;
    if (s3) {
      c.call('input_usb_serial_attach', { attached: true });
      const r = c.call('continue', { cycles: 1000000 });
      s = { position: r.after.cycle, stop: r.stop.reason };
    } else {
      c.call('resume');
      for (let i = 0; i < 10; i++) {
        s = c.call('step_slice', { positions: 100000, instructions: 200000, events: 200000 });
        if (s.fault_count || s.stop_reason?.kind !== 'LogicalBudget') break;
      }
    }
    d.position = s.position;
    d.stop = s3 ? s.stop : s.stop_reason.kind;
    d.faults = s.fault_count ?? null;
    const parts = s3
      ? c.call('parts')
      : Object.fromEntries(Object.entries(s.parts).map(([k, v]) => [k, v.view]));
    d.displays = Object.entries(parts ?? {})
      .filter(([k, v]) => v.pixels != null || v.frames != null)
      .map(([k, v]) => [k, v.pixels, v.frames]);
    out[f.slice(0, -4)] = d;
    console.log(f, d.position, d.stop, d.faults, d.displays);
  } finally {
    await c.dispose();
  }
}
const payload = JSON.stringify(out, null, 2) + '\n';
const report = 'website/data/sample-report.json';
if (process.argv.includes('--check')) {
  if (payload !== readFileSync(report, 'utf8'))
    throw Error('Sample results changed. Review before publishing.');
} else writeFileSync(report, payload);
