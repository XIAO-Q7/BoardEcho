#!/usr/bin/env node
import { parseArgs } from 'node:util';
import { readFile, stat } from 'node:fs/promises';
import { createHash, randomUUID } from 'node:crypto';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { validateExperiment } from '../packages/protocol/dist/experiment-plan.js';
import { pinParts } from '../packages/protocol/dist/automation.js';
import { serve } from './mcp-stdio.mjs';
import { execute } from './mcp-runner.mjs';

const { values } = parseArgs({
  options: {
    catalog: { type: 'string' },
    native: { type: 'string' },
    'timeout-ms': { type: 'string' },
    help: { type: 'boolean' },
  },
});
if (values.help) {
  console.error('node tools/mcp.mjs [--catalog projects.json] [--native EXECUTABLE] [--timeout-ms 60000]');
  process.exit(0);
}
const catalog = resolve(
  values.catalog ?? fileURLToPath(new URL('../examples/mcp/projects.json', import.meta.url)),
);
const native = values.native === undefined ? undefined : resolve(values.native);
const timeout = Number(values['timeout-ms'] ?? 60000);
if (!Number.isSafeInteger(timeout) || timeout < 100 || timeout > 600000)
  throw Error('Invalid timeout: 100..600000 ms');
const hash = (b) => createHash('sha256').update(b).digest('hex');
const size = (value) => Buffer.byteLength(JSON.stringify(value));
const validName = (x) => typeof x === 'string' && /^[a-zA-Z0-9_-]{1,64}$/.test(x);
const projects = new Map();
function keys(value, names) {
  if (
    !value ||
    typeof value !== 'object' ||
    Array.isArray(value) ||
    Object.keys(value).some((k) => !names.includes(k))
  )
    throw Error('Unexpected field. Allowed: ' + names.join(', '));
}
async function bounded(file, max) {
  const info = await stat(file);
  if (!info.isFile() || info.size > max) throw Error('File exceeds limit or is not a regular file');
  const data = await readFile(file);
  if (data.length > max) throw Error('File exceeds limit');
  return data;
}
async function json(file) {
  return JSON.parse((await bounded(file, 256 * 1024)).toString('utf8'));
}
// Only this operator-selected document supplies paths. Demos are not merged into a private catalog.
const config = await json(catalog);
keys(config, ['version', 'projects']);
if (
  config.version !== 1 ||
  !Array.isArray(config.projects) ||
  !config.projects.length ||
  config.projects.length > 32
)
  throw Error('Expected catalog v1 with 1..32 projects');
for (const entry of config.projects) {
  keys(entry, ['id', 'firmware', 'case', 'circuit', 'parts', 'allowSteps']);
  const { id, allowSteps = false } = entry;
  if (!validName(id) || projects.has(id) || typeof allowSteps !== 'boolean')
    throw Error('Invalid or duplicate project');
  const local = (file) => resolve(dirname(catalog), file);
  const firmware = local(entry.firmware);
  const image = await bounded(firmware, 16 * 1024 * 1024);
  const plan = await json(local(entry.case));
  if (entry.circuit !== undefined) {
    const doc = await json(local(entry.circuit));
    if (
      plan.board !== undefined ||
      doc.target !== plan.target ||
      !doc.board ||
      doc.firmware !== undefined ||
      doc.format !== undefined
    )
      throw Error('Expected one matching plain circuit');
    plan.board = doc.board;
  }
  const firmwareSha256 = hash(image);
  const parts = (entry.parts ?? []).map(local);
  if (plan.firmwareSha256 !== undefined && plan.firmwareSha256 !== firmwareSha256)
    throw Error('Firmware SHA-256 mismatch');
  plan.firmwareSha256 = firmwareSha256;
  pinParts(plan, await Promise.all(parts.map(async (file) => hash(await bounded(file, 8 * 1024 * 1024)))));
  validateExperiment(plan, image, 4096);
  if (size(plan) > 24576) throw Error('MCP plan exceeds 24 KiB');
  projects.set(id, {
    firmware,
    parts,
    plan,
    info: { id, target: plan.target, firmwareSha256, allowSteps, steps: plan.steps.length },
  });
}
const project = { type: 'string', description: 'Authorized project ID from boardecho_list_projects' };
const runId = { type: 'string', description: 'ID returned by run or rerun in this connection' };
const sections = ['plan', 'steps', 'initial', 'events', 'inputs', 'fault'];
const pos = { type: 'integer', minimum: 0, maximum: 10000000000 };
const label = { type: 'string', minLength: 1, maxLength: 64 };
// Discovery hints only. Automation v1 is the authority for each op's required fields and target support.
const steps = {
  type: 'array',
  minItems: 1,
  maxItems: 1024,
  description:
    'Optional replacement Automation v1 steps, only if allowSteps. See describe for the template. Last step must check a result.',
  items: {
    type: 'object',
    required: ['op'],
    additionalProperties: false,
    properties: {
      op: {
        type: 'string',
        enum: ['at', 'atUs', 'input', 'part', 'pin', 'edges', 'memory', 'register', 'waitUart'],
      },
      position: pos,
      us: pos,
      until: pos,
      poll: { type: 'integer', minimum: 1, maximum: 1000000 },
      from: pos,
      input: {
        type: 'object',
        required: ['kind'],
        additionalProperties: false,
        properties: {
          kind: { type: 'string', enum: ['press', 'switch', 'uart_rx', 'part_input'] },
          key: label,
          part: label,
          value: { type: ['boolean', 'number', 'string'] },
          component: label,
          timing: { type: 'string', enum: ['burst', 'frame'] },
          text: { type: 'string' },
        },
      },
      pin: label,
      part: label,
      field: label,
      port: label,
      name: label,
      text: { type: 'string' },
      core: { type: 'integer', enum: [0, 1] },
      address: { type: 'integer', minimum: 0, maximum: 4294967295 },
      hex: { type: 'string' },
      equals: { description: 'Exact expected value, or ordered level array for edges.' },
    },
  },
};
function tool(name, description, properties = {}, required = [], readOnlyHint = true) {
  return {
    name: `boardecho_${name}`,
    description,
    inputSchema: { type: 'object', properties, required, additionalProperties: false },
    annotations: { readOnlyHint, destructiveHint: false, openWorldHint: false },
  };
}
const tools = [
  tool('list_projects', 'List authorized projects, targets and firmware hashes. No paths or firmware bytes.'),
  tool(
    'describe',
    'Show the pinned Automation v1 case, wiring delta and permission to replace steps.',
    { project },
    ['project'],
  ),
  tool(
    'run',
    'Run an authorized virtual board from reset. No live hardware. status=failed means a measured failure, not a tool error. Check evidence by runId.',
    { project, steps },
    ['project'],
    false,
  ),
  tool(
    'evidence',
    'Read a stored simulation result without advancing the clock. Events contain actual timestamps and numeric UART bytes. Initial levels are separate. Only the last four runs are retained.',
    {
      runId,
      section: { type: 'string', enum: sections },
      channel: { type: 'string', description: 'Optional exact event channel, e.g. gpiob.0 or usart1' },
      offset: { type: 'integer', minimum: 0 },
      limit: { type: 'integer', minimum: 1, maximum: 100 },
    },
    ['runId', 'section'],
  ),
  tool(
    'rerun',
    'Repeat the exact pinned case on a fresh instance and compare evidence digests. The original verdict may be failed.',
    { runId },
    ['runId'],
    false,
  ),
];
const runs = new Map();
let busy = false;
function evidence(run, args) {
  const { section, offset = 0, limit = 32, channel } = args;
  if (
    !sections.includes(section) ||
    !Number.isSafeInteger(offset) ||
    offset < 0 ||
    !Number.isInteger(limit) ||
    limit < 1 ||
    limit > 100
  )
    throw Error('Choose a valid section, offset and limit (1..100)');
  if (
    channel !== undefined &&
    (section !== 'events' || typeof channel !== 'string' || !channel || channel.length > 64)
  )
    throw Error('Channel is for events only');
  const { result, plan } = run;
  let rows;
  switch (section) {
    case 'fault':
      rows = result.fault ? [result.fault] : [];
      break;
    case 'plan':
      rows = [plan];
      break;
    case 'inputs':
      if (!result.transcript) throw Error('No STM32 input recording; inspect step receipts');
      rows = result.transcript.inputs;
      break;
    case 'events':
      rows = channel ? result.events.filter((e) => e.channel === channel) : result.events;
      break;
    default:
      rows = result[section];
  }
  if (offset > rows.length) throw Error('Offset past end');
  const items = [];
  let used = 0;
  for (const row of rows.slice(offset, offset + limit)) {
    used += size(row);
    if (used > 24576) {
      if (!items.length) throw Error('Item exceeds 24 KiB; request a smaller experiment');
      break;
    }
    items.push(row);
  }
  const next = offset + items.length;
  return {
    runId: args.runId,
    section,
    offset,
    total: rows.length,
    items,
    next: next < rows.length ? next : null,
  };
}
async function call(tool, args, signal) {
  keys(args, Object.keys(tool.inputSchema.properties));
  if (tool.name === 'boardecho_list_projects')
    return { backend: native ? 'native' : 'wasm', projects: [...projects.values()].map((p) => p.info) };
  const prev = runs.get(args.runId);
  if (tool.inputSchema.required.includes('runId') && !prev) throw Error('Unknown or expired runId');
  if (tool.name === 'boardecho_evidence') return evidence(prev, args);
  const p = projects.get(prev?.project ?? args.project);
  if (!p) throw Error('Choose an authorized project ID');
  if (tool.name === 'boardecho_describe')
    return {
      project: p.info,
      plan: p.plan,
      guide:
        'Absolute at(position) or atUs(us,until); input(input:{kind:press|switch,part,value:boolean}, {kind:part_input,part,key,value?} or STM32 {kind:uart_rx,component,timing:frame|burst,text}); advance before checking. Assertions: waitUart(port,text,until,poll?), part(part,field,equals), pin(pin,equals), edges(pin,from,equals:levels[]), register(name,equals,core?), memory(address,hex,core?). until is a position, not microseconds. GPIO levels: high,low,floating,conflict.',
    };
  if (busy) throw Error('One experiment is already running; wait or cancel it');
  let plan = prev?.plan ?? p.plan;
  if (args.steps !== undefined) {
    if (!p.info.allowSteps) throw Error('Custom steps not authorized for this project');
    plan = { ...plan, steps: args.steps };
    if (size(plan) > 24576) throw Error('MCP plan exceeds 24 KiB');
  }
  busy = true;
  try {
    const image = await bounded(p.firmware, 16 * 1024 * 1024);
    if (hash(image) !== p.info.firmwareSha256)
      throw Error('Firmware SHA-256 changed; reload the authorized catalog');
    validateExperiment(plan, image, 4096);
    const { engine, digest, result } = await execute({
      firmware: p.firmware,
      parts: p.parts,
      plan,
      native,
      timeout,
      signal,
    });
    signal.throwIfAborted();
    const id = randomUUID();
    if (runs.size >= 4) runs.delete(runs.keys().next().value);
    runs.set(id, { project: p.info.id, plan, digest, result });
    const failure = result.failure && { ...result.failure, message: result.failure.message.slice(0, 1024) };
    return {
      runId: id,
      project: p.info.id,
      status: result.status,
      firmwareSha256: plan.firmwareSha256,
      engine,
      digest,
      steps: result.steps.length,
      events: result.events.length,
      hasFault: !!result.fault,
      failure,
      ...(prev ? { matches: digest === prev.digest } : {}),
    };
  } finally {
    busy = false;
  }
}
await serve(tools, call);
