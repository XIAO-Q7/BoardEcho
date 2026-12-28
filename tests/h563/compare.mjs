// Run Cube EXTI and three independent DMA IRQ probes through both production transports.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { NativeBoard } from '../../packages/local-bridge/dist/native.js';
import { build } from 'esbuild';
import { launchBrowser } from '../browser.mjs';

const elf = await readFile('target/h5/GPIO_EXTI/app.elf', 'base64');
const commands = [
  ['load', { target: 'stm32h563zi', firmware_base64: elf, use_reference_board: true }],
  ['resume', {}],
  ['step_slice', { instructions: 50000 }],
];
for (const value of [true, false, true, false]) {
  commands.push(['input', { kind: 'press', part: 'b1', value }], ['step_slice', { instructions: 5000 }]);
}
const probes = [];
for (const [name, target] of [
  ['F429', 'stm32f429zi'],
  ['U585', 'stm32u585ci'],
  ['H563', 'stm32h563zi'],
]) {
  probes.push([target, await readFile(`target/h5/dma-${name}/app.elf`, 'base64')]);
}
const extra = await Promise.all(
  [
    ['watch', 7],
    ['rtos', 18],
    ['stream', 15],
    ['retain', 10],
    ['wake', 7],
    ['deep', 8],
    ['identity', 16],
    ['rtc_access', 10],
  ].map(async ([name, words]) => [name, words, await readFile(`target/h5/${name}/app.elf`, 'base64')]),
);
const usb = await Promise.all(
  ['hid_generic_inout', 'cdc_msc'].map(async (name) => [
    name,
    await readFile(`target/h5/${name}/app.elf`, 'base64'),
  ]),
);
// USB host outside the MCU. Discover endpoints from descriptors supplied by the guest.
function usbDevice(core, [name, firmware_base64]) {
  core.call('load', { target: 'stm32h563zi', firmware_base64, use_reference_board: false });
  core.call('resume', {});
  for (let i = 0; i < 9; i++) core.call('step_slice', { instructions: 20000, positions: 20000 });
  const trace = [];
  function token(transaction, endpoint = 0, data = []) {
    const { accepted_position } = core.call('input', {
      kind: 'usb_host',
      component: 'usb',
      transaction,
      endpoint,
      data,
    });
    const { pc, executed, position, usb_in } = core.call('step_slice', {
      instructions: 16000,
      positions: 16000,
    });
    trace.push({ transaction, endpoint, accepted_position, pc, executed, position, usb_in });
    if (
      usb_in.length > 1 ||
      usb_in.some(
        (x) =>
          x.endpoint !== endpoint ||
          x.component !== 'usb' ||
          x.position <= accepted_position ||
          x.position > position,
      )
    )
      throw Error('bad USB timing or endpoint');
    return usb_in.length ? (usb_in[0].hex.match(/../g) ?? []).map((x) => parseInt(x, 16)) : undefined;
  }
  function get(ep) {
    for (let n = 0; n < 4; n++) {
      const b = token('in', ep);
      if (b !== undefined) return b;
    }
    throw Error(`${name}: missing response on ${ep}`);
  }
  function control(setup) {
    token('setup', 0, setup);
    if (!(setup[0] & 128)) {
      if (get(0).length !== 0) throw Error('expected status ZLP');
      return [];
    }
    const buf = [];
    while (buf.length < setup[6]) {
      const chunk = get(0);
      buf.push(...chunk);
      if (chunk.length < 64) break;
    }
    token('out');
    return buf;
  }
  token('reset');
  const dev = control([128, 6, 0, 1, 0, 0, 18, 0]);
  control([0, 5, 7, 0, 0, 0, 0, 0]);
  const cfg = control([128, 6, 0, 2, 0, 0, 255, 0]);
  control([0, 9, 1, 0, 0, 0, 0, 0]);
  const ep = {};
  let cls;
  for (let at = 0; at < cfg.length; at += cfg[at]) {
    if (!(cfg[at] >= 2 && at + cfg[at] <= cfg.length)) throw Error('bad USB descriptor');
    if (cfg[at + 1] === 4) cls = cfg[at + 5];
    if (cfg[at + 1] === 5) {
      const addr = cfg[at + 2];
      ep[`${cls}:${addr >> 7}`] = addr & 15;
    }
  }
  const hid = name === 'hid_generic_inout';
  const iface = hid ? 3 : 10;
  const payload = Array.from({ length: hid ? 64 : 11 }, (_, i) => (i * 19) & 255);
  token('out', ep[`${iface}:0`], payload);
  const echo = get(ep[`${iface}:1`]);
  const storage = [];
  if (!hid) {
    const block = Array.from({ length: 512 }, (_, i) => (i * 31 + 13) & 255);
    for (const [tag, opcode] of [
      [72, 42],
      [73, 40],
    ]) {
      const cmd = Array(31).fill(0);
      cmd.splice(0, 5, 85, 83, 66, 67, tag);
      cmd[9] = 2;
      cmd[12] = opcode === 40 ? 128 : 0;
      cmd[14] = 10;
      cmd[15] = opcode;
      cmd[20] = 12;
      cmd[23] = 1;
      token('out', ep['8:0'], cmd);
      for (let at = 0; at < 512; at += 64) {
        if (opcode === 40) storage.push(...get(ep['8:1']));
        else token('out', ep['8:0'], block.slice(at, at + 64));
      }
      const status = get(ep['8:1']);
      if (
        status.length !== 13 ||
        status.slice(0, 5).join() !== [85, 83, 66, 83, tag].join() ||
        status.slice(8).some((x) => x)
      )
        throw Error('bad MSC CSW');
    }
  }
  token('reset');
  if (token('in', ep[`${iface}:1`]) !== undefined) throw Error('stale USB packet after reset');
  return { name, dev, cfg, echo, storage, trace };
}
function exercise(core, { commands, probes, extra, usb }) {
  const rows = [];
  for (const [op, args] of commands) {
    const reply = core.call(op, args);
    if (op === 'step_slice') {
      const { position, executed, simulated_seconds, pc, parts } = reply;
      const { clock_hz } = core.call('inspect', { kind: 'uart_status', generation: reply.generation });
      rows.push({ position, executed, simulated_seconds, pc, parts, clock_hz });
    }
  }
  const dma = [];
  for (const [target, firmware_base64] of probes) {
    core.call('load', { target, firmware_base64 });
    core.call('resume', {});
    const snapshots = [];
    for (const instructions of [2048, 128, 128, 128, 128, 128, 128, 128, 128, 16928]) {
      const { position, executed, pc, simulated_seconds } = core.call('step_slice', { instructions });
      const read = (addr, len) => core.call('inspect', { kind: 'ram', addr, len }).hex;
      snapshots.push({
        position,
        executed,
        pc,
        simulated_seconds,
        result: read('0x20000000', 16),
        dst: read('0x20002000', 1024),
      });
    }
    dma.push({ target, snapshots });
  }
  const observed = [];
  for (const [name, count, firmware_base64] of extra) {
    core.call('load', { target: 'stm32h563zi', firmware_base64, use_reference_board: false });
    core.call('resume', {});
    for (let slice = 0; slice < 120; slice++) {
      const { position, executed, simulated_seconds, pc } = core.call('step_slice', {
        instructions: 10000,
        positions: 10000,
      });
      const { hex } = core.call('inspect', { kind: 'ram', addr: '0x20040000', len: 4 * count });
      const words = hex.match(/.{8}/g).map((x) => parseInt(x.match(/../g).reverse().join(''), 16));
      if ((name === 'identity' ? words.at(-1) >= 3 : words.at(-1) === 1) || slice === 119) {
        observed.push({ name, words, position, executed, simulated_seconds, pc });
        break;
      }
    }
  }
  return { rows, dma, observed, devices: usb.map((test) => usbDevice(core, test)) };
}
const native = await NativeBoard.create(process.env.BOARDECHO_BOARD_BIN ?? 'target/release/boardecho-board');
try {
  const expected = exercise(native, { commands, probes, extra, usb });
  const browser = await launchBrowser();
  try {
    const page = await browser.newPage();
    const bundle = await build({
      stdin: {
        contents: `import { WasiKernelBrowser } from './packages/protocol/dist/browser.js';
        ${usbDevice.toString()}
        ${exercise.toString()}
        window.runTest = async commands => exercise(await WasiKernelBrowser.create(new URL('/vendor/kernel/', location.href)), commands);`,
        resolveDir: process.cwd(),
      },
      bundle: true,
      write: false,
      platform: 'browser',
    });
    // Local assets only; no listening server or network traffic required.
    await page.route('**/*', async (route) => {
      const file = new URL(route.request().url()).pathname.slice(1);
      if (!file) return route.fulfill({ contentType: 'text/html', body: '<!doctype html>' });
      if (!/^(packages\/protocol\/dist\/[\w-]+\.js|vendor\/kernel\/[\w.-]+)$/.test(file))
        return route.abort();
      return route.fulfill({ path: file });
    });
    await page.goto('http://boardecho.test/');
    await page.addScriptTag({ content: bundle.outputFiles[0].text });
    const checked = await page.evaluate((args) => window.runTest(args), { commands, probes, extra, usb });
    assert.deepEqual(checked, expected);
    for (const [i, device] of checked.devices.entries()) {
      assert.equal(device.dev.length, 18);
      assert.deepEqual(device.dev.slice(0, 2), [18, 1]);
      assert.equal(device.cfg.length, i === 0 ? 41 : 98);
      assert.equal(device.cfg[2], device.cfg.length);
      assert.deepEqual(
        device.echo,
        Array.from({ length: i === 0 ? 64 : 11 }, (_, j) => (j * 19) & 255),
      );
      if (i === 1)
        assert.deepEqual(
          device.storage,
          Array.from({ length: 512 }, (_, j) => (j * 31 + 13) & 255),
        );
      console.log(
        'Native / Chromium USB',
        device.name,
        device.trace.length,
        'tokens, echo',
        device.echo.length,
        'MSC',
        device.storage.length,
      );
    }
    console.log('Native / Chromium WASM probes', JSON.stringify(checked.observed));
    const [watch, rtos, stream, retain, wake, deep, identity, rtcAccess] = checked.observed.map(
      (x) => x.words,
    );
    // Rev X. Fresh simulated power-on, not a warm reset with external bypass retained.
    assert.deepEqual(
      identity,
      [
        0x2b, 0, 0x13, 0x410fd214, 0x10076484, 0x40800, 0x800, 4, 0x001003e8, 0x10110021, 0x11000011, 0x40,
        0x30, 0x200, 0x563ca11b, 3,
      ],
    );
    assert.deepEqual(
      rtcAccess,
      [0x1000101, 0x33, 0x1000102, 0x44, 0x1234, 0x7700, 0x1000101, 0, 0x1000101, 1],
    );
    assert.deepEqual(watch, [0x0c000000, 2, 0x44000000, 2, 0x24000000, 0, 1]);
    assert.deepEqual(rtos.slice(0, 4), [1, 5, 4, 30]);
    assert.equal(rtos[5], 60);
    assert.notEqual(rtos[4], rtos[6]);
    assert.deepEqual(rtos.slice(7), [1, 2, 3, 4, 5, 0, 2, 5, 8, 11, 1]);
    assert.deepEqual(stream.slice(0, 10), [16, 16, 128, 512, 1024, 1536, 2048, 2559, 3071, 3583]);
    assert(stream[10] & 256);
    assert(stream[11] & 256);
    assert.deepEqual(stream.slice(12), [3584, 4095, 1]);
    assert.deepEqual(retain, [1, 65536, 2, 2, 1, 789, 0x4770202a, 1, 42, 1]);
    assert.deepEqual(deep, [1, 32, 1, 0, 64, 0x56789abc, 0, 1]);
    assert.equal(wake[0], 2);
    assert.equal(wake[1], 4);
    assert(wake[2] & 2);
    assert.deepEqual(wake.slice(3), [0x13572468, 0x13572468, 0, 1]);
    for (const { target, snapshots } of checked.dma) {
      const last = snapshots.at(-1);
      const result = Buffer.from(last.result, 'hex');
      const ht = result.readUInt32LE(0);
      assert(ht > 0 && ht <= 512, `${target}: half-transfer handler too late`);
      assert.equal(result.readUInt32LE(4), 0);
      assert.equal(result.readUInt32LE(8), 2);
      assert.equal(result.readUInt32LE(12), 1);
      const dst = Buffer.from(last.dst, 'hex');
      for (let i = 0; i < 256; i++) assert.equal(dst.readUInt32LE(i * 4), 0x5a5a0001 + 3 * i);
      assert(
        snapshots.some((s) => s.dst.startsWith('01005a5a') && s.dst.endsWith('00000000')),
        `${target}: no partial copy observed`,
      );
      console.log(
        target,
        'DMA: HT bytes left',
        ht,
        'TC bytes left 0; 2 ISR entries; full 1024 bytes verified',
      );
    }
    const actual = checked.rows;
    assert.deepEqual(
      actual.map((row) => row.parts.ld1.view.on),
      [false, false, true, true, false],
    );
    // Two falling edges invoke EXTI. Stacking advances hardware, not icount.
    assert.equal(actual.at(-1).executed, 70000);
    assert.deepEqual(
      actual.map(({ position, executed }) => position - executed),
      [0, 0, 12, 12, 24],
    );
    assert.ok(actual.every((row) => row.clock_hz === 250000000));
    console.log(
      'Native / Chromium WASM:',
      actual.map(({ parts, ...r }) => ({ ...r, led: parts.ld1.view.on })),
    );
  } finally {
    await browser.close();
  }
} finally {
  await native.dispose();
}
