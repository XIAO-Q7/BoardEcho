import assert from 'node:assert/strict';
import { WasiKernelNode } from '../packages/protocol/dist/node.js';
const core = await WasiKernelNode.create();
try {
  const desc = core.call('describe');
  const src = desc.part_catalog.find((s) => s.type === 'signal_generator');
  assert(src, 'missing signal generator');
  assert.equal(src.pins[0].kind, 'analog');
  const validate = (params, pin = 'gpioa.3', target = 'stm32f429zi') =>
    core.call('validate_board', {
      target,
      use_reference_board: false,
      board: {
        parts: [{ id: 'src', type: src.type, params }],
        nets: [{ pins: [pin, 'src.OUT'], pull: 'none' }],
      },
    });
  for (const wave of ['dc', 'sine', 'square', 'triangle', 'saw'])
    assert.equal(validate({ wave }).ok, true, wave);
  for (const p of [
    { wave: 'other' },
    { hz: 0 },
    { hz: 100001 },
    { amplitude_mv: 2500, offset_mv: 1000 },
    { phase_deg: 361 },
    { offset_mv: 3301 },
  ])
    assert.equal(validate(p).ok, false, JSON.stringify(p));
  assert(!validate({}, 'gpiod.15').ok);
  console.log('PASS signal source catalog, configuration and ADC pin checks');
} finally {
  await core.dispose();
}
