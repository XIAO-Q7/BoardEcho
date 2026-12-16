import { readFileSync as read, mkdtempSync, rmSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createHash } from 'node:crypto';
import assert from 'node:assert/strict';
const sdk = 'part-sdk/encoder/',
  part = sdk + 'quadrature.part.wasm',
  sha = createHash('sha256').update(read(part)).digest('hex');
const dir = mkdtempSync(join(tmpdir(), 'tb-external-'));
try {
  const invoke = (args, status, firmware = sdk + 'decoder.elf') => {
    const p = spawnSync(
      process.execPath,
      ['tools/experiment.mjs', ...args, '--firmware', firmware],
      { encoding: 'utf8' },
    );
    assert.equal(p.status, status, p.stdout + p.stderr);
    return JSON.parse(p.stdout);
  };
  for (const [mode, serial, step] of [
    ['normal', 'R+-', null],
    ['swap', 'R-+', 8],
    ['open', 'R', 7],
  ]) {
    const reference = join(dir, mode),
      status = step ? 1 : 0;
    const summary = invoke(
      [sdk + 'case.json', '--circuit', sdk + mode + '.json', '--part', part, '--out', reference],
      status,
    );
    const report = JSON.parse(read(reference + '/report.json'));
    assert.equal(summary.failure?.step ?? null, step);
    assert.deepEqual(report.plan.partSha256, [sha]);
    const trace = report.result.transcript;
    assert.deepEqual(trace.part_modules, { quadrature: sha });
    assert.deepEqual(
      trace.inputs.map((e) => [e.position, e.event.value.key]),
      [
        [5000, 'cw'],
        [30000, 'ccw'],
      ],
    );
    const events = report.result.events;
    assert.equal(
      String.fromCharCode(...events.filter((e) => e.kind === 'uart_tx').map((e) => e.value)),
      serial,
    );
    if (mode === 'normal')
      assert.deepEqual(
        events.filter((e) => e.channel.startsWith('gpiod.') && e.position >= 5000).map((e) => e.position),
        [8200, 11400, 14600, 17800, 33200, 36400, 39600, 42800],
      );
    const locked = reference + '/case.json';
    assert.match(invoke([locked], 2).message, /Part SHA/);
    if (process.env.BOARDECHO_BOARD_BIN) {
      const target = reference + '-native';
      const alt = invoke(
        [locked, '--part', part, '--native', process.env.BOARDECHO_BOARD_BIN, '--out', target],
        status,
      );
      assert.equal(alt.backend, 'native');
      assert.equal(alt.digest, summary.digest);
      assert.deepEqual(JSON.parse(read(target + '/report.json')).result, report.result);
    }
    console.log('PASS', mode, serial, summary.digest);
  }
  // Check the actual SDK image against the published display text. A failed
  // load cannot substitute for the firmware reporting a disconnected clock.
  const lcd = 'part-sdk/devices/lcd1602';
  for (const wiring of ['normal', 'open']) {
    const out = join(dir, 'lcd-' + wiring);
    const status = wiring === 'normal' ? 0 : 1;
    const args = [lcd + '.case.json', '--circuit', `${lcd}.${wiring}.json`, '--part', lcd + '.part.wasm'];
    const run = invoke([...args, '--out', out], status, lcd + '.elf');
    const result = JSON.parse(read(join(out, 'report.json'))).result;
    const bytes = result.events.filter((e) => e.kind === 'uart_tx' && e.channel === 'usart1');
    assert.equal(String.fromCharCode(...bytes.map((e) => e.value)), status ? 'NO' : 'OK');
    if (process.env.BOARDECHO_BOARD_BIN) {
      const native = invoke([...args, '--native', process.env.BOARDECHO_BOARD_BIN], status, lcd + '.elf');
      assert.equal(native.digest, run.digest);
    }
    console.log('PASS LCD1602', wiring, run.digest);
  }
} finally {
  rmSync(dir, { recursive: true, force: true });
}
