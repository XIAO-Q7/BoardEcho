import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { WasiKernelNode } from '@boardecho/protocol/node';
import * as protocol from '@boardecho/protocol';

assert.equal(typeof protocol.runExperiment, 'function', 'Public deterministic experiment runner');
const image = (name) => readFile(`packages/web-app/public/samples/${name}.elf`);
const fw = await image('f429-button-led-uart');
const noop = await image('f429-noop');
const job = {
  version: 1,
  target: 'stm32f429zi',
  steps: [
    { op: 'waitUart', port: 'usart1', text: 'F', until: 4096 },
    { op: 'at', position: 12000 },
    { op: 'input', input: { kind: 'press', part: 'b1', value: true } },
    { op: 'at', position: 24000 },
    { op: 'part', part: 'ld1', field: 'on', equals: true },
    { op: 'input', input: { kind: 'press', part: 'b1', value: false } },
    { op: 'at', position: 36000 },
    { op: 'part', part: 'ld1', field: 'on', equals: false },
    { op: 'edges', pin: 'gpiob.0', from: 12000, equals: ['high', 'low'] },
  ],
};
const core = await WasiKernelNode.create();
try {
  const run = (spec, bytes = fw, slice = 4096) => protocol.runExperiment(core, spec, bytes, { slice });
  const report = run(job);
  assert.equal(report.status, 'passed', JSON.stringify(report.failure));
  assert.equal(report.steps[0].actual.position, 364);
  assert.deepEqual(
    report.transcript.inputs.map((x) => x.position),
    [12000, 24000],
  );
  assert.deepEqual(
    report.events.filter((x) => x.channel === 'gpiob.0').map((e) => e.position),
    [13, 12011, 24005],
  );
  assert.deepEqual(report, run(job, fw, 97));
  const negative = run({ ...job, steps: job.steps.slice(1) }, noop);
  assert.equal(negative.status, 'failed');
  assert.equal(negative.failure.step, 4);
  console.log('PASS public API: UART, press, release, wave, deterministic split and real no-op');
  const timed = {
    ...job,
    steps: [
      { op: 'memory', address: 0x08000000, hex: '00000120' },
      { op: 'register', name: 'sp', equals: 0x20010000 },
      { op: 'at', position: 11980 },
      { op: 'atUs', us: 750, until: 12010 },
      ...job.steps.slice(2),
      { op: 'pin', pin: 'gpiob.0', equals: 'low' },
      { op: 'input', input: { kind: 'uart_rx', component: 'usart1', text: 'AB', timing: 'frame' } },
      { op: 'at', position: 39000 },
      { op: 'part', part: 'ld1', field: 'toggles', equals: 2 },
    ],
  };
  const t = run(timed);
  assert.equal(t.status, 'passed', JSON.stringify(t.failure));
  assert.deepEqual(
    t.transcript.inputs.map((x) => x.position),
    [12000, 24000, 36160, 36320],
  );
  assert.deepEqual(
    t.events.filter((x) => x.kind === 'uart_rx').map((e) => e.value),
    [65, 66],
  );
  assert.deepEqual(t, run(timed, fw, 777));
  const wait = (until) => run({ ...job, steps: [{ ...job.steps[0], until }] });
  assert.equal(wait(363).failure.code, 'timeout');
  assert.equal(wait(364).status, 'passed');
  assert.equal(run({ ...job, steps: [job.steps[0], job.steps[0]] }).failure.code, 'timeout');
  assert.equal(
    run({ ...job, steps: [job.steps[0], { op: 'at', position: 1 }, job.steps[4]] }).failure.code,
    'past',
  );
  assert.equal(
    run({ ...job, steps: [{ op: 'atUs', us: 50, until: 2 }, job.steps[4]] }).failure.code,
    'timeout',
  );
  assert.equal(run({ ...job, firmwareSha256: 'a'.repeat(64) }).status, 'error');
  for (const step of [
    { op: 'at', position: -1 },
    { op: 'at', position: NaN },
    { op: 'at', position: 1, typo: true },
    { op: 'waitUart', port: 'usart1', text: '', until: 99 },
    { op: 'memory', address: 0, hex: '1' },
    { op: 'unrecognized' },
  ])
    assert.throws(() => run({ ...job, steps: [step, job.steps[4]] }));
  console.log('PASS timing, memory, registers, UART framing, deadline equality, past and identity checks');
  const name = 'esp32s3-ram-gpio-uart';
  const { target, board } = JSON.parse(await readFile(`examples/${name}/circuit.json`));
  const s3 = {
    version: 1,
    target,
    board,
    steps: [
      { op: 'at', position: 12000 },
      { op: 'input', input: { kind: 'press', part: 'btn', value: true } },
      { op: 'at', position: 24000 },
      { op: 'part', part: 'btn', field: 'pressed', equals: true },
      { op: 'edges', pin: 'gpio.0', from: 12000, equals: ['low'] },
    ],
  };
  const esp = await image(name);
  const s = run(s3, esp);
  assert.equal(s.status, 'passed', JSON.stringify(s.failure));
  assert.deepEqual(s, run(s3, esp, 751));
  assert.equal(s.steps[2].seconds, 0.00015);
  assert.equal(s.transcript, undefined);
  console.log('PASS S3 circuit input, levels and quanta');
  const early = run({
    ...job,
    steps: [job.steps[1], job.steps[2], { op: 'part', part: 'b1', field: 'pressed', equals: false }],
  });
  assert.equal(early.status, 'error', 'a queued input is not a new observation');
  const pending = run({
    ...job,
    steps: [
      job.steps[1],
      { op: 'input', input: { kind: 'uart_rx', component: 'usart1', timing: 'frame', text: 'AB' } },
      { op: 'at', position: 12161 },
      { op: 'register', name: 'primask', equals: 0 },
    ],
  });
  assert.equal(pending.status, 'error', 'the last queued byte has not arrived yet');
  const fault = Buffer.alloc(0x110);
  fault.writeUInt32LE(0x20004000, 0);
  fault.writeUInt32LE(0x08000101, 4);
  fault.writeUInt32LE(0x08000109, 12);
  fault.writeUInt16LE(0xde00, 0x100);
  fault.writeUInt16LE(0xe7fe, 0x108);
  const crash = run(job, fault);
  assert.equal(crash.failure.code, 'fault');
  assert.equal(crash.fault.registers.pc, 0x08000100);
  assert.equal(crash.failure.position, crash.fault.position);
  assert.deepEqual(crash, run(job, fault, 1));
  assert.equal(run(job).status, 'passed', 'critical stops release capture');
  console.log('PASS pending input guards, first-fault timestamp, independent rerun');
} finally {
  await core.dispose();
}
