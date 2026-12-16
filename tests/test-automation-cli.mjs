import assert from 'node:assert/strict';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { spawnSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
const root = await mkdtemp(join(tmpdir(), 'boardecho-cli-'));
const fw = 'packages/web-app/public/samples/f429-button-led-uart.elf';
const noop = 'packages/web-app/public/samples/f429-noop.elf';
const sample = 'examples/automation/button.json';
const output = join(root, 'results');
function cli(code, ...args) {
  const res = spawnSync(process.execPath, ['tools/experiment.mjs', ...args], {
    encoding: 'utf8',
    timeout: 30000,
  });
  assert.equal(res.status, code, res.stderr.slice(-400));
  return JSON.parse(res.stdout);
}
try {
  const ok = cli(0, sample, '--firmware', fw, '--out', output);
  assert.equal(ok.status, 'passed');
  const data = async (name) => JSON.parse(await readFile(join(output, name), 'utf8'));
  const report = await data('report.json'),
    replay = await data('case.json');
  assert.deepEqual(report.result.transcript, await data('transcript.json'));
  assert.equal(replay.firmwareSha256, report.result.firmwareSha256);
  assert(!JSON.stringify(report).includes('firmware_base64'));
  const repeat = cli(0, join(output, 'case.json'), '--firmware', fw);
  assert.equal(repeat.digest, ok.digest);
  const bad = cli(1, 'examples/automation/wiring.json', '--firmware', noop, '--out', join(root, 'bad'));
  assert.equal(bad.failure.step, 5);
  assert.equal(bad.failure.code, 'assertion');
  assert.equal(cli(2, join(output, 'case.json'), '--firmware', noop).status, 'error');
  assert.equal(cli(2, sample, '--firmware', fw, '--out', output).status, 'error');
  assert.deepEqual(report, await data('report.json'));
  const malformed = join(root, 'invalid.json');
  await writeFile(malformed, '{}');
  assert.equal(cli(2, malformed, '--firmware', fw).status, 'error');
  if (process.env.BOARDECHO_BOARD_BIN)
    assert.equal(
      cli(0, sample, '--firmware', fw, '--native', process.env.BOARDECHO_BOARD_BIN).digest,
      ok.digest,
    );
  console.log('PASS CLI: pass, actual failure, bad config, digest, no overwrites, replay');
} finally {
  await rm(root, { recursive: true, force: true });
}
