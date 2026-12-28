// The very same firmware runs with connected and open circuits.
import { readFile } from 'node:fs/promises';
import { NativeBoard } from '../../packages/local-bridge/dist/native.js';
import { launchBrowser } from '../browser.mjs';
import { build } from 'esbuild';
import assert from 'node:assert/strict';
const modules = await Promise.all(
  ['w25q128', 'bme280'].map(async (name) => Array.from(await readFile(`part-sdk/devices/${name}.part.wasm`))),
);
const firmware_base64 = await readFile('target/h5/buses/app.elf', 'base64');
async function exercise(core, { modules, firmware_base64 }) {
  for (const bytes of modules) await core.partPlugins.registerWasm(Uint8Array.from(bytes));
  const parts = [
    { id: 'flash', type: 'w25q128' },
    { id: 'sensor', type: 'bme280' },
  ];
  const nets = [
    ['gpioa.4', 'flash.CS', 'up'],
    ['gpioa.5', 'flash.CLK'],
    ['gpioa.6', 'flash.MISO'],
    ['gpioa.7', 'flash.MOSI'],
    ['gpiob.6', 'sensor.SCL', 'up'],
    ['gpiob.7', 'sensor.SDA', 'up'],
  ].map(([a, b, pull = 'none']) => ({ pins: [a, b], pull }));
  const rows = [];
  for (const disconnect of ['none', 'flash.MISO', 'sensor.SDA']) {
    const board = {
      parts,
      nets: nets.filter((x) => !x.pins.includes(disconnect)),
      use_reference_board: false,
    };
    core.call('load', { target: 'stm32h563zi', board, use_reference_board: false, firmware_base64 });
    core.call('resume', {});
    for (let i = 0; i < 60; i++) {
      const s = core.call('step_slice', { instructions: 10000, positions: 10000 });
      const { hex } = core.call('inspect', { kind: 'ram', addr: '0x20040000', len: 44 });
      const words = hex.match(/.{8}/g).map((x) => parseInt(x.match(/../g).reverse().join(''), 16));
      if (words[10] || i === 59) {
        rows.push({ disconnect, words, pc: s.pc, executed: s.executed, position: s.position });
        break;
      }
    }
  }
  return rows;
}
const native = await NativeBoard.create(process.env.BOARDECHO_BOARD_BIN ?? 'target/release/boardecho-board');
try {
  const input = { modules, firmware_base64 };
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
    for (const { words: w, disconnect } of actual) {
      assert.equal(w[10], 1);
      assert(w[0] & 256);
      assert(!(w[1] & 8));
      assert(w[2] & 8);
      assert(w[3] & 256);
      if (disconnect === 'flash.MISO') assert.notEqual(w[4], 0xef4018);
      else assert.equal(w[4], 0xef4018);
      if (disconnect === 'sensor.SDA') {
        assert(w[5] & 16);
        assert.equal(w[8], 0);
      } else {
        assert(w[5] & 2);
        assert(w[6] & 64);
        assert(w[7] & 4);
        assert.equal(w[8], 0x60);
        assert(w[9] & 32);
      }
    }
    console.log('PASS pin-level SPI DMA and I2C repeated START, including disconnections');
  } finally {
    await browser.close();
  }
} finally {
  await native.dispose();
}
