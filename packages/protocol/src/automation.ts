import type { SessionCore } from './core.js';
import type { SignalBatch, SignalEvent } from './signals.js';
import type {
  FaultHistory,
  FaultRecord,
  LoadResponse,
  Receipt,
  StateSnapshot,
  TranscriptBundle,
  Scalar,
} from './types.js';
import { validateExperiment, type ExperimentPlan } from './experiment-plan.js';
export type { ExperimentPlan, ExperimentStep } from './experiment-plan.js';

type Point = { position: number; seconds: number };
export interface ExperimentReport {
  version: 1;
  status: 'passed' | 'failed' | 'error';
  firmwareSha256: string;
  initial: SignalEvent[];
  events: SignalEvent[];
  steps: (Point & { op: string; actual: unknown })[];
  transcript?: TranscriptBundle;
  fault?: FaultRecord;
  failure?: Point & { step: number; code: string; message: string };
}
class Stop extends Error {
  constructor(
    readonly code: string,
    message: string,
  ) {
    super(message);
  }
}

/** Pin bytes, not paths. A catalog can pin without instantiating a board. */
export function pinParts(plan: ExperimentPlan, hashes: string[]) {
  const sorted = [...hashes].sort();
  if (new Set(sorted).size !== sorted.length) throw Error('Duplicate part module');
  if (plan.partSha256 !== undefined && JSON.stringify(plan.partSha256) !== JSON.stringify(sorted))
    throw Error('Part SHA-256 mismatch. Supply the matching .part.wasm files.');
  if (sorted.length) plan.partSha256 = sorted;
}

const prepared = new WeakMap<object, string[]>();
/** Use a fresh dedicated core for each module set. Call before running a pinned plan. */
export async function prepareExperimentParts(core: SessionCore, plan: ExperimentPlan, modules: Uint8Array[]) {
  const files = modules.map((bytes) => Uint8Array.from(bytes));
  const hashes = await Promise.all(
    files.map(async (bytes) =>
      Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', bytes)), (b) =>
        b.toString(16).padStart(2, '0'),
      ).join(''),
    ),
  );
  pinParts(plan, hashes);
  for (const file of files) {
    const { part } = await core.partPlugins.registerWasm(file);
    if (!plan.board?.parts?.some((p) => p.type === part.type && !p.remove))
      throw Error(`Unused part module: ${part.type}`);
  }
  prepared.set(core, [...(plan.partSha256 ?? [])]);
}

/** Run synchronously on a dedicated (never a live UI) core. The caller owns disposal. */
export function runExperiment(
  core: Pick<SessionCore, 'call'>,
  plan: ExperimentPlan,
  firmware: Uint8Array,
  options: { slice?: number } = {},
): ExperimentReport {
  const slice = options.slice ?? 4096;
  const pins = validateExperiment(plan, firmware, slice);
  if (JSON.stringify(prepared.get(core) ?? []) !== JSON.stringify(plan.partSha256 ?? []))
    throw Error('Prepare the matching part modules before execution');
  const s3 = plan.target === 'esp32s3';
  const call = core.call.bind(core);
  const report: ExperimentReport = {
    version: 1,
    status: 'error',
    firmwareSha256: '',
    steps: [],
    events: [],
    initial: [],
  };
  let point: Point = { position: 0, seconds: 0 };
  let index = 0,
    capturing = false,
    running = false,
    loaded = false;
  let budget = 1_000_000;
  let generation: number;
  let observeAfter = -1;
  const levels = new Map<string, string>();
  function drain() {
    const batch = call<SignalBatch>('signals_read');
    if (batch.generation !== generation || batch.position !== point.position)
      throw Error('Capture lost its session');
    if (batch.dropped || report.events.length + batch.events.length > 65536)
      throw Error(`Incomplete capture (dropped: ${batch.dropped}, limit: 65536)`);
    report.events.push(...batch.events);
    for (const e of batch.events) if (e.kind === 'pin') levels.set(e.channel, String(e.value));
  }
  function advance(end: number, observeIdle = false) {
    if (end < point.position) throw new Stop('past', 'Cannot move backwards');
    if (!s3 && !running && end > point.position) {
      call('resume');
      running = true;
    }
    while (point.position < end) {
      if (--budget < 0) throw Error('Slice limit reached');
      const before = point.position;
      const count = Math.min(slice, end - before);
      if (s3) {
        const { after, stop } = call<{ after: { cycle: number; quanta: number }; stop: { reason: string } }>(
          'continue',
          { cycles: count },
        );
        point = { position: after.cycle, seconds: after.quanta / 480_000_000 };
        drain();
        if (stop.reason !== 'budget') throw new Stop('stopped', JSON.stringify(stop));
      } else {
        const state = call<StateSnapshot>('step_slice', {
          positions: count,
          instructions: 1000000,
          events: 1000000,
        });
        point = { position: state.position, seconds: state.simulated_seconds };
        drain();
        if (state.fault_count) {
          // The core is already at the end of this slice. Use the retained site,
          // not the later poll position, as the end of the evidence window.
          const [first] = call<FaultHistory>('inspect', { kind: 'fault_history', generation }).events;
          if (!first) throw Error('Missing fault site');
          report.fault = first;
          report.events = report.events.filter((e) => e.position <= first.position);
          throw new Stop('fault', `Cortex-M fault at PC 0x${first.registers.pc.toString(16)}`);
        }
        const stop = state.stop_reason;
        // A final TX may be followed by WFI in the same observation window.
        // Only waitUart can consume this shorter window. Never advance to a
        // fictitious poll position or suppress a fault/other stop.
        if (
          observeIdle &&
          typeof stop === 'object' &&
          stop?.kind === 'Idle' &&
          point.position > before &&
          point.position <= before + count
        ) {
          running = false;
          return stop;
        }
        if (
          !stop ||
          typeof stop === 'string' ||
          !['LogicalBudget', 'InstructionBudget', 'EventBudget'].includes(stop.kind)
        )
          throw new Stop('stopped', JSON.stringify(stop));
      }
      if (point.position <= before || point.position > before + count)
        throw Error('Invalid progress at position fence');
    }
  }
  try {
    let text = '';
    for (let i = 0; i < firmware.length; i += 32768)
      text += String.fromCharCode(...firmware.subarray(i, i + 32768));
    const base64 = btoa(text);
    const load = call<LoadResponse>('load', {
      target: plan.target,
      board: plan.board,
      ...(s3
        ? { boot_mode: 'ram_elf', elf: { base64 } }
        : { use_reference_board: plan.board?.use_reference_board, firmware_base64: base64 }),
    });
    loaded = true;
    generation = load.generation;
    if ('boot_mode' in load) report.firmwareSha256 = load.elf_sha256 ?? '';
    else {
      const trace = call<TranscriptBundle>('transcript_export');
      report.firmwareSha256 = trace.firmware_sha256;
      if (
        JSON.stringify(Object.values(trace.part_modules ?? {}).sort()) !==
        JSON.stringify(plan.partSha256 ?? [])
      )
        throw Error('Loaded part modules differ from the case');
    }
    if (!report.firmwareSha256) throw Error('Missing firmware identity');
    if (plan.firmwareSha256 && report.firmwareSha256 !== plan.firmwareSha256)
      throw Error('Firmware SHA-256 mismatch');
    const first = call<SignalBatch>('signals_start', { pins, uart: true });
    capturing = true;
    report.initial = first.events;
    for (const e of first.events) if (e.kind === 'pin') levels.set(e.channel, String(e.value));
    if (
      first.dropped ||
      first.position !== 0 ||
      first.generation !== generation ||
      pins.some((p) => !levels.has(p))
    )
      throw Error('Invalid initial capture');
    for (const step of plan.steps) {
      index++;
      let actual: unknown = null;
      let expected: unknown;
      if (!['at', 'atUs', 'input', 'waitUart'].includes(step.op) && point.position <= observeAfter)
        throw Error('Advance beyond the queued input before observing its effects');
      switch (step.op) {
        case 'at':
          advance(step.position);
          break;
        case 'atUs': {
          // The clock may change at any instruction. Never extrapolate from a frequency sample.
          const goal = step.us / 1e6;
          if (point.seconds > goal || point.position > step.until)
            throw new Stop('past', 'Virtual time already elapsed');
          while (point.seconds < goal) {
            if (point.position >= step.until) throw new Stop('timeout', 'Virtual time fence not reached');
            advance(point.position + 1);
          }
          break;
        }
        case 'input': {
          const receipt = call<Receipt>('input', { ...step.input, generation });
          actual = receipt;
          const at = 'cycle' in receipt ? receipt.cycle : receipt.accepted_position;
          const paced = step.input.kind === 'uart_rx' && step.input.timing === 'frame';
          if (!Number.isSafeInteger(at) || (paced ? at < point.position : at !== point.position))
            throw Error('Unexpected input receipt');
          observeAfter = point.position;
          drain();
          break;
        }
        case 'memory': {
          if (running) {
            call('pause');
            running = false;
          }
          actual = call<{ hex: string }>('inspect', {
            kind: 'memory',
            space: 'cpu',
            generation,
            position: point.position,
            addr: step.address,
            core_id: step.core ?? 0,
            len: step.hex.length / 2,
          }).hex.toLowerCase();
          expected = step.hex.toLowerCase();
          break;
        }
        case 'register': {
          const regs = s3
            ? call<{ registers: Record<string, number> }>('read_regs', { core_id: step.core ?? 0 }).registers
            : call<Record<string, number>>('inspect', { kind: 'registers' });
          if (!Object.hasOwn(regs, step.name)) throw Error('Unknown register');
          actual = regs[step.name];
          expected = step.equals;
          break;
        }
        case 'pin':
          actual = levels.get(step.pin);
          expected = step.equals;
          break;
        case 'waitUart': {
          // Poll boundaries are part of the experiment, not a property of the transport.
          let cursor = report.events.length;
          const wanted = new TextEncoder().encode(step.text);
          const bytes: number[] = [];
          while (!actual && point.position < step.until) {
            const idle = advance(Math.min(point.position + (step.poll ?? 256), step.until), true);
            for (; cursor < report.events.length; cursor++) {
              const e = report.events[cursor];
              if (e.kind !== 'uart_tx' || e.channel !== step.port) continue;
              bytes.push(e.value);
              const start = bytes.length - wanted.length;
              if (start >= 0 && wanted.every((b, i) => bytes[start + i] === b)) {
                actual = { position: e.position, seconds: e.seconds };
                break;
              }
            }
            if (idle && !actual) throw new Stop('stopped', JSON.stringify(idle));
          }
          if (!actual) throw new Stop('timeout', `No match on ${step.port} by position ${step.until}`);
          break;
        }
        case 'part': {
          const view = s3
            ? call<Record<string, Record<string, Scalar>> | null>('parts')?.[step.part]
            : call<StateSnapshot>('state').parts[step.part]?.view;
          if (!view || !Object.hasOwn(view, step.field)) throw Error('Unknown part field');
          actual = view[step.field];
          expected = step.equals;
          break;
        }
        case 'edges':
          if (step.from > point.position) throw new Stop('past', 'Empty observation window');
          actual = report.events
            .filter((e) => e.kind === 'pin' && e.channel === step.pin && e.position >= step.from)
            .map((e) => e.value);
          expected = step.equals;
          break;
      }
      report.steps.push({ ...point, op: step.op, actual });
      if (expected !== undefined && JSON.stringify(actual) !== JSON.stringify(expected))
        throw new Stop('assertion', `Expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`);
    }
    if (!s3) {
      report.transcript = call<TranscriptBundle>('transcript_export');
      if (report.transcript.inputs.some((input) => input.position > point.position))
        throw Error('Experiment ends with pending input');
    }
    report.status = 'passed';
  } catch (e) {
    report.status = e instanceof Stop ? 'failed' : 'error';
    const { position, seconds } = report.fault ?? point;
    report.failure = {
      position,
      seconds,
      step: index,
      code: e instanceof Stop ? e.code : 'runtime',
      message: e instanceof Error ? e.message : String(e),
    };
  } finally {
    try {
      if (capturing) call('signals_stop');
    } finally {
      if (running) call('pause');
    }
  }
  if (loaded && !s3 && !report.transcript) report.transcript = call<TranscriptBundle>('transcript_export');
  return report;
}
