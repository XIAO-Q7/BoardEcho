import { WasiKernelBrowser } from '@boardecho/protocol/browser';

// One worker per selected ELF. The front panel advances one bounded slice per
// transition; holding a key does not burn a core running a perpetual polling loop.
const lab = new URL('./lab/', self.location.href);
const pins = ['gpioc.13', 'gpiob.0'];
const levels = new Map();
let tx = '';
let core, generation;
function record(batch) {
  if (batch.dropped || batch.generation !== generation) throw Error('Incomplete capture');
  for (const e of batch.events) {
    if (e.kind === 'pin') levels.set(e.channel, e.value);
    if (e.kind === 'uart_tx' && e.channel === 'usart1') tx += String.fromCharCode(e.value);
  }
}
async function boot(sample) {
  if (!['f429-button-led-uart', 'f429-noop'].includes(sample)) throw Error('Unknown example');
  const [instance, elf] = await Promise.all([
    WasiKernelBrowser.create(new URL('kernel/', lab)),
    fetch(new URL(`samples/${sample}.elf`, lab)),
  ]);
  if (!elf.ok) throw Error(`ELF: ${elf.status}`);
  const bytes = new Uint8Array(await elf.arrayBuffer());
  core = instance;
  ({ generation } = core.call('load', {
    target: 'stm32f429zi',
    firmware_base64: bytes.toBase64 ? bytes.toBase64() : btoa(String.fromCharCode(...bytes)),
  }));
  record(core.call('signals_start', { pins, uart: true }));
  core.call('resume');
}
self.onmessage = async ({ data }) => {
  try {
    if (data.sample) await boot(data.sample);
    else core.call('input', { generation, kind: 'press', part: 'b1', value: data.down });
    const s = core.call('step_slice', { positions: 12000, instructions: 100000, events: 100000 });
    if (s.fault_count || s.stop_reason?.kind !== 'LogicalBudget') throw Error('Execution stopped');
    record(core.call('signals_read'));
    self.postMessage({
      levels: pins.map((p) => levels.get(p)),
      tx,
      down: s.parts.b1.view.pressed,
      lit: s.parts.ld1.view.on,
      position: s.position,
    });
  } catch (e) {
    self.postMessage({ error: String(e) });
  }
};
