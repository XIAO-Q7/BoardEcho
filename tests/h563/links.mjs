// The very same firmware runs with connected and open circuits.
import { readFile } from 'node:fs/promises';
import { NativeBoard } from '../../packages/local-bridge/dist/native.js';
import { launchBrowser } from '../browser.mjs';
import { build } from 'esbuild';
import assert from 'node:assert/strict';
// No host NIC or socket: the same ordered virtual peer drives both engines.
function exercise(core, images) {
  const out = {};
  const load = (name, board) => {
    core.call('load', {
      target: 'stm32h563zi',
      firmware_base64: images[name],
      use_reference_board: board?.use_reference_board ?? true,
      ...(board ? { board } : {}),
    });
    core.call('resume', {});
  };
  const ram = (n) => {
    const { hex } = core.call('inspect', { kind: 'ram', addr: 0x20040000, len: n * 4 });
    return hex.match(/.{8}/g).map((x) => parseInt(x.match(/../g).reverse().join(''), 16));
  };
  const finish = (n, step = 5000) => {
    const packets = [];
    for (let i = 0; i < 100; i++) {
      const s = core.call('step_slice', { instructions: step, positions: step });
      packets.push(...s.ethernet_tx);
      if (s.stop_reason.kind === 'Breakpoint')
        return {
          pc: s.pc,
          position: s.position,
          executed: s.executed,
          seconds: s.simulated_seconds,
          words: ram(n),
          packets,
        };
      if (!['LogicalBudget', 'EventBudget', 'InstructionBudget'].includes(s.stop_reason.kind))
        throw Error(JSON.stringify(s.stop_reason));
    }
    throw Error('no BKPT');
  };
  load('latency');
  out.latency = finish(24);
  load('bank');
  out.bank = finish(19);
  load('ether');
  core.call('step_slice', { instructions: 20000, positions: 20000 });
  const request =
    'ffffffffffff02000000000208060001080006040001020000000002c0000202000000000000c0000201'.padEnd(120, '0');
  for (const fault of ['crc', 'none']) {
    core.call('input', { kind: 'ethernet', component: 'eth', hex: request, fault });
    if (fault === 'crc') {
      core.call('step_slice', { instructions: 5000, positions: 5000 });
      if (ram(5)[4] !== 0) throw Error('bad FCS accepted');
    }
  }
  out.arp = finish(8);
  for (const open of [true, false]) {
    const nets = [
      ['gpiob.10', 'NCS'],
      ['gpiof.10', 'CLK'],
      ['gpiof.8', 'IO0'],
      ['gpiof.9', 'IO1'],
      ['gpiof.7', 'IO2'],
      ['gpiof.6', 'IO3'],
    ]
      .filter(([, p]) => !open || p !== 'IO1')
      .map(([pad, p]) => ({ pins: [pad, 'nor.' + p], pull: 'none' }));
    load('xip', { use_reference_board: false, parts: [{ id: 'nor', type: 'octo_nor' }], nets });
    out[open ? 'open' : 'xip'] = finish(9);
    if (!open) {
      load('links_hal', { use_reference_board: true, parts: [{ id: 'nor', type: 'octo_nor' }], nets });
      out.hal = finish(10);
    }
  }
  return out;
}
const native = await NativeBoard.create(process.env.BOARDECHO_BOARD_BIN ?? 'target/release/boardecho-board');
try {
  const input = Object.fromEntries(
    await Promise.all(
      ['ether', 'xip', 'latency', 'bank', 'links_hal'].map(async (n) => [
        n,
        await readFile(`target/h5/${n}/app.elf`, 'base64'),
      ]),
    ),
  );
  const reference = await exercise(native, input);
  console.log('native', JSON.stringify(reference));
  const browser = await launchBrowser();
  try {
    const page = await browser.newPage();
    const bundle = await build({
      stdin: {
        contents: `import {WasiKernelBrowser} from './packages/protocol/dist/browser.js';\n${exercise.toString()}\nwindow.exercise=async data=>exercise(await WasiKernelBrowser.create(new URL('/vendor/kernel/',location.href)),data);`,
        resolveDir: process.cwd(),
      },
      bundle: true,
      write: false,
      platform: 'browser',
    });
    await page.route('**/*', async (route) => {
      const file = new URL(route.request().url()).pathname.slice(1);
      if (!file) return route.fulfill({ contentType: 'text/html', body: '<!doctype html>' });
      if (!/^vendor\/kernel\/[\w.-]+$/.test(file)) return route.abort();
      return route.fulfill({ path: file });
    });
    await page.goto('https://boardecho.test/');
    await page.addScriptTag({ content: bundle.outputFiles[0].text });
    const actual = await page.evaluate((input) => window.exercise(input), input);
    console.log('browser', JSON.stringify(actual));
    assert.deepEqual(actual, reference);
    assert.deepEqual(actual.latency.words.slice(0, 13), [1, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
    assert.equal(actual.bank.words[18], 1);
    assert.deepEqual(actual.arp.words.slice(0, 4), [7, 0xc131, 65535, 1]);
    assert.equal(actual.arp.words[4] & 0x8041, 0x8041);
    assert.equal(actual.arp.words[7], 1);
    assert.equal(actual.arp.packets.length, 1);
    assert.equal(
      actual.arp.packets[0].hex,
      '02000000000202000000000108060001080006040002020000000001c0000201020000000002c0000202'.padEnd(120, '0'),
    );
    assert.deepEqual(actual.hal.words, [0, 0, 7, 0, 0xc131, 0, 0, 0, 0xef4014, 1]);
    assert.equal(actual.open.words[1], 0xffffff);
    assert.equal(actual.open.words[7], 0);
    assert.deepEqual(actual.xip.words.slice(1), [0xef4014, 0x4770202a, 42, 0xffffffff, 23, 1, 1, 0x4770202a]);
    console.log('PASS Rev X timing, Ethernet ARP, external NOR and repeated XIP');
  } finally {
    await browser.close();
  }
} finally {
  await native.dispose();
}
