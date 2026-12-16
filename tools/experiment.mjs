#!/usr/bin/env node
// Only the caller supplies paths. No filenames, module imports or commands come from a case.
import { parseArgs } from 'node:util';
import { readFile, stat, mkdir, writeFile } from 'node:fs/promises';
import { createHash } from 'node:crypto';
import { resolve, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { runExperiment, prepareExperimentParts } from '../packages/protocol/dist/automation.js';
import { WasiKernelNode } from '../packages/protocol/dist/node.js';

const hash = (b) => createHash('sha256').update(b).digest('hex');
const encode = (value) => JSON.stringify(value, null, 2) + '\n';
const usage =
  'node tools/experiment.mjs CASE.json --firmware FILE [--circuit circuit.json] [--part FILE.part.wasm]... [--out NEW_DIR] [--native EXECUTABLE]';
async function bounded(file, limit) {
  const info = await stat(file);
  if (!info.isFile() || info.size > limit) throw Error(`Expected a regular file of at most ${limit} bytes`);
  const bytes = await readFile(file);
  if (bytes.length > limit) throw Error('File exceeds limit');
  return bytes;
}
const json = async (file) => JSON.parse((await bounded(file, 2 * 1024 * 1024)).toString('utf8'));
async function main() {
  const { positionals, values } = parseArgs({
    allowPositionals: true,
    options: {
      firmware: { type: 'string' },
      circuit: { type: 'string' },
      part: { type: 'string', multiple: true },
      out: { type: 'string' },
      native: { type: 'string' },
      help: { type: 'boolean' },
    },
  });
  if (values.help) {
    console.log(usage);
    return;
  }
  if (positionals.length !== 1 || !values.firmware || Object.values(values).includes('')) throw Error(usage);
  const spec = await json(positionals[0]);
  if (values.circuit) {
    const doc = await json(values.circuit);
    if (
      spec.board !== undefined ||
      doc.target !== spec.target ||
      !doc.board ||
      doc.firmware !== undefined ||
      doc.format !== undefined
    )
      throw Error('Use one matching circuit, not an experiment or a second board');
    spec.board = doc.board;
  }
  const image = await bounded(values.firmware, 16 * 1024 * 1024);
  const firmwareSha256 = hash(image);
  if (spec.firmwareSha256 !== undefined && spec.firmwareSha256 !== firmwareSha256)
    throw Error('Firmware SHA-256 mismatch');
  const plan = { ...spec, firmwareSha256 };

  const vendor = fileURLToPath(new URL('../vendor/kernel/', import.meta.url));
  const native = values.native && resolve(values.native);
  const backend = native ? 'native' : 'wasm';
  const engine = {
    backend,
    sha256: hash(await readFile(native || join(vendor, 'core.wasm'))),
    processors: {},
  };
  for (const file of ['processors.json', 'esp32s3-processors.json'])
    engine.processors[file] = hash(await readFile(join(vendor, file)));
  const core = native
    ? await (await import('../packages/local-bridge/dist/native.js')).NativeBoard.create(native)
    : await WasiKernelNode.create(vendor);
  let result;
  try {
    const files = await Promise.all((values.part ?? []).map((file) => bounded(file, 8 * 1024 * 1024)));
    await prepareExperimentParts(core, plan, files);
    if (Buffer.byteLength(encode(plan)) > 2 * 1024 * 1024) throw Error('Combined replay case exceeds 2 MiB');
    result = runExperiment(core, plan, image);
  } finally {
    await core.dispose();
  }
  const digest = hash(JSON.stringify({ plan, result }));
  const summary = {
    status: result.status,
    target: plan.target,
    backend,
    firmwareSha256,
    digest,
    steps: result.steps.length,
    events: result.events.length,
    failure: result.failure,
  };
  if (values.out) {
    const dir = resolve(values.out);
    await mkdir(dir, { mode: 0o700 });
    const save = (name, body) => writeFile(join(dir, name), body, { flag: 'wx', mode: 0o600 });
    const lines = [
      `${result.status.toUpperCase()} · ${plan.target} · ${backend}`,
      `Firmware: ${firmwareSha256}`,
      `Evidence: ${digest}`,
      '',
    ];
    for (const [i, row] of result.steps.entries())
      lines.push(`${i + 1}. ${row.op} @ ${row.position} (${row.seconds} s) → ${JSON.stringify(row.actual)}`);
    if (result.failure) lines.push(`STOP: ${JSON.stringify(result.failure)}`);
    await save('case.json', encode(plan));
    if (result.transcript) await save('transcript.json', encode(result.transcript));
    await save('report.txt', lines.join('\n') + '\n');
    // Write the machine-readable report last. Do not signal success for partial output.
    await save('report.json', encode({ format: 'twinbench.run', version: 1, engine, digest, plan, result }));
  }
  console.log(JSON.stringify(summary));
  process.exitCode = { passed: 0, failed: 1, error: 2 }[result.status];
}
main().catch((e) => {
  console.log(JSON.stringify({ status: 'error', message: e instanceof Error ? e.message : String(e) }));
  process.exitCode = 2;
});
