import { wasmBytes } from './part-plugins.js';
import type { SessionCore } from './core.js';
import type { Board, StopEvidence } from './types.js';
import type { CircuitDelta, Frame, LoadResponse, SpeedTarget, StateSnapshot, Target } from './types.js';
import type { SignalBatch } from './signals.js';
export type SessionEvent =
  | { type: 'signals'; batch: SignalBatch }
  | { type: 'state'; state: StateSnapshot; target: Target }
  | { type: 'frame'; frame: Frame }
  | { type: 'error'; error: string }
  | { type: 'loaded'; load: LoadResponse };
const FRAME_MS = 16;
const WORK_BUDGET_MS = 10;
const MIN_SLICE = 2048;
const MAX_ARM_SLICE = 1_000_000;
const MAX_ARM_POS = 10_000_000;
const MAX_ARM_EVENTS = 1_000_000;
const MAX_S3_SLICE = 10_000_000;
const S3_QUANTA_PER_SEC = 480_000_000;
// The controller retains 1024 packets, at most one per virtual millisecond.
// Don't rely on wall-clock frame cadence to service a fast-forwarded device.
const S3_CAPTURE_INTERVAL_SEC = 0.128;
const SPEED_WINDOW_MS = 450;
function normalizeSpeed(value: unknown): SpeedTarget {
  if (value === 'max') return 'max';
  const n = Number(value);
  if (!Number.isFinite(n) || n <= 0) throw Error('Invalid speed target: ' + String(value));
  return Math.min(1000, Math.max(0.01, n));
}
function mergeSnapshots(prev: StateSnapshot | undefined, next: StateSnapshot): StateSnapshot {
  if (!prev) return next;
  return {
    ...next,
    uart_tx: prev.uart_tx.length ? [...prev.uart_tx, ...next.uart_tx] : next.uart_tx,
    diagnostics: prev.diagnostics.length ? [...prev.diagnostics, ...next.diagnostics] : next.diagnostics,
    soft_warnings: prev.soft_warnings.length
      ? [...prev.soft_warnings, ...next.soft_warnings]
      : next.soft_warnings,
  };
}
/** Single owner of the execution clock. All reactor access is synchronous within a turn. */
export class KernelSession {
  private timer?: ReturnType<typeof setTimeout>;
  private immediate?: ReturnType<typeof setImmediate>;
  private wake?: MessageChannel;
  private nextPresentationMs = 0;
  private request?: Record<string, unknown>;
  private staged?: CircuitDelta;
  private evidence?: StopEvidence;
  private speedTarget: SpeedTarget = 'max';
  private adaptiveSlice = 4096;
  private lastTickWallMs?: number;
  private simCreditSec = 0;
  private samples: { wall: number; sim: number; exec: number; pos: number }[] = [];
  private posPerSimSec = 16_000_000;
  private execPerSimSec = 16_000_000;
  private actualSpeed = 0;
  private ips = 0;
  private lastSnapshot?: StateSnapshot;
  private lease?: { token: number; generation: number; owner: object };
  private nextLease = 0;
  releaseSignals(owner?: object, reason = 'Disconnected') {
    if (this.lease && (!owner || this.lease.owner === owner)) this.flushSignals(reason);
  }
  private flushSignals(ended?: string) {
    const lease = this.lease;
    if (!lease) return;
    let batch: SignalBatch;
    try {
      const data = this.core.call<SignalBatch>('signals_read');
      if (data.generation !== lease.generation) throw Error('Session changed');
      batch = { ...data, token: lease.token };
      if (batch.dropped) ended = 'Capture buffer full';
    } catch (e) {
      ended = String(e);
      batch = {
        generation: lease.generation,
        token: lease.token,
        position: this.lastSnapshot?.position ?? 0,
        seconds: this.lastSnapshot?.simulated_seconds ?? 0,
        events: [],
        dropped: 0,
      };
    }
    if (ended) {
      this.lease = undefined;
      batch.ended = ended;
      try {
        this.core.call('signals_stop');
      } catch (e) {
        batch.ended += `: ${e}`;
      }
    }
    this.emit({ type: 'signals', batch });
  }
  private s3UsbTxCursor = 0;
  private frameChecksums = new Map<string, string>();
  readonly frames = new Map<string, Frame>();
  stageCircuit(target: Target, board: CircuitDelta) {
    if (target !== this.target) return;
    const wiring = (v?: CircuitDelta) =>
      JSON.stringify([v?.use_reference_board ?? true, v?.parts ?? [], v?.nets ?? []]);
    this.staged = wiring(board) === wiring(this.request?.board as CircuitDelta) ? undefined : board;
    this.refreshControls();
  }
  target?: Target;
  lastLoad?: LoadResponse;
  constructor(
    readonly core: SessionCore,
    private emit: (e: SessionEvent) => void,
    private debuggerAttached = () => false,
  ) {}
  registerPartPlugin(bytes: Uint8Array, name?: string) {
    return this.core.partPlugins.registerWasm(bytes, name);
  }
  unregisterPartPlugin(id: string) {
    return this.core.partPlugins.unregister(id);
  }
  registerChip(toml: string, sourceName?: string) {
    return this.core.call<import('./types.js').RegisterChipResponse>('register_chip', {
      toml,
      source_name: sourceName,
    });
  }
  importBoard(toml: string, sourceName?: string) {
    return this.core.call<import('./types.js').BoardPackResponse>('import_board', {
      toml,
      source_name: sourceName,
    });
  }
  unregisterChip(id: string) {
    return this.core.call<{ ok: true; id: string }>('unregister_chip', { id });
  }
  stop() {
    clearTimeout(this.timer);
    this.timer = undefined;
    if (this.immediate) clearImmediate(this.immediate);
    this.immediate = undefined;
    this.wake?.port1.close();
    this.wake?.port2.close();
    this.wake = undefined;
  }
  private resetPacing() {
    this.lastTickWallMs = undefined;
    this.simCreditSec = 0;
    this.samples = [];
    this.actualSpeed = 0;
    this.ips = 0;
    this.adaptiveSlice = 4096;
  }
  private recordSample(wall: number, s: StateSnapshot) {
    const prev = this.samples.at(-1);
    if (prev && (s.simulated_seconds < prev.sim || s.executed < prev.exec)) this.samples = [];
    else if (prev && s.simulated_seconds > prev.sim) {
      const dSim = s.simulated_seconds - prev.sim;
      if (s.position > prev.pos) {
        const rate = (s.position - prev.pos) / dSim;
        if (Number.isFinite(rate) && rate > 0) this.posPerSimSec = this.posPerSimSec * 0.7 + rate * 0.3;
      }
      if (s.executed > prev.exec) {
        const rate = (s.executed - prev.exec) / dSim;
        if (Number.isFinite(rate) && rate > 0) this.execPerSimSec = this.execPerSimSec * 0.7 + rate * 0.3;
      }
    }
    this.samples.push({ wall, sim: s.simulated_seconds, exec: s.executed, pos: s.position });
    while (this.samples.length > 2 && wall - this.samples[1].wall > SPEED_WINDOW_MS) this.samples.shift();
    const oldest = this.samples[0];
    const dWall = (wall - oldest.wall) / 1000;
    if (dWall >= 0.04) {
      this.actualSpeed = Math.max(0, (s.simulated_seconds - oldest.sim) / dWall);
      this.ips = Math.max(0, (s.executed - oldest.exec) / dWall);
    }
  }
  private annotate(s: StateSnapshot): StateSnapshot {
    const running = s.state === 'Running';
    return {
      ...s,
      wiring_pending: !!this.staged,
      target_speed: this.speedTarget,
      actual_speed: running ? this.actualSpeed : 0,
      ips: running ? this.ips : 0,
    };
  }
  private publish(s: StateSnapshot) {
    const out = this.annotate(s);
    if (this.s3) this.nextPresentationMs = performance.now() + FRAME_MS;
    this.lastSnapshot = out;
    this.emit({ type: 'state', state: out, target: this.target! });
    if (this.lease) this.flushSignals(this.debuggerAttached() ? 'Debugger attached' : undefined);
    for (const [id, p] of Object.entries(out.parts)) {
      if (p.type === 'st7789') {
        const checksum = typeof p.view?.checksum === 'string' ? p.view.checksum : '';
        if (checksum && this.frameChecksums.get(id) === checksum && this.frames.has(id)) {
          continue;
        }
        const frame = this.core.frame(id);
        if (frame) {
          frame.generation = out.generation;
          if (checksum) this.frameChecksums.set(id, checksum);
          this.frames.set(id, frame);
          this.emit({ type: 'frame', frame });
        }
      }
    }
    return out;
  }
  private get s3() {
    return this.lastLoad && 'boot_mode' in this.lastLoad ? this.lastLoad : undefined;
  }
  private refreshControls() {
    if (this.s3 && this.lastSnapshot?.state === 'Running') this.observe();
    else if (this.lastSnapshot)
      this.publish({ ...this.lastSnapshot, uart_tx: [], diagnostics: [], soft_warnings: [] });
  }
  private readS3Serial(position: number) {
    const uart_tx: StateSnapshot['uart_tx'] = [];
    const soft_warnings: StateSnapshot['soft_warnings'] = [];
    const read = (from: number) =>
      this.core.call<{ next: number; end: number; packets: { bytes: number[] }[] }>('usb_serial_tx', {
        from,
        limit: 64,
      });
    let from = this.s3UsbTxCursor;
    let page;
    try {
      page = read(from);
    } catch (error) {
      // External execution (e.g. a debugger) can outrun the capture ring.
      // Recover only a confirmed gap; never turn other failures into empty output.
      const { first } = this.core.call<{ first: number }>('usb_serial_state');
      if (first <= from) throw error;
      const lost = first - from;
      soft_warnings.push({
        kind: 'UsbCaptureOverrun',
        source: 'usb_serial',
        detail: `${lost} USB packets expired before observation`,
        occurrences: lost,
        first_position: position,
        last_position: position,
        continuation_rule: 'Read from the earliest retained packet',
      });
      from = first;
      page = read(from);
    }
    // Observation is synchronous. Commit only after reading the entire bounded backlog.
    const end = page.end;
    const bytes: number[] = [];
    for (;;) {
      for (const packet of page.packets) bytes.push(...packet.bytes);
      if (page.next === end) break;
      if (page.next <= from || page.next > end) throw Error('Invalid USB capture page');
      from = page.next;
      page = read(from);
    }
    if (bytes.length) {
      uart_tx.push({
        component: 'usb_serial',
        hex: bytes.map((b) => b.toString(16).padStart(2, '0')).join(''),
        text: new TextDecoder().decode(Uint8Array.from(bytes)),
      });
    }
    this.s3UsbTxCursor = end;
    return { uart_tx, soft_warnings };
  }
  private readS3Snapshot(
    state: StateSnapshot['state'],
    stop_reason: StateSnapshot['stop_reason'] = null,
  ): StateSnapshot {
    const status = this.core.call<{
      generation: number;
      executed: number;
      cursor: { cycle: number; quanta: number };
    }>('state');
    const cores = this.core.call<{ pc: number }[]>('cores');
    const views = this.core.call<Record<string, Record<string, import('./types.js').Scalar>> | null>('parts');
    const board = this.s3?.board;
    const parts: StateSnapshot['parts'] = {};
    if (board && typeof board !== 'string')
      for (const p of board.parts) {
        if (p.type) parts[p.id] = { type: p.type, view: views?.[p.id] ?? {} };
      }

    return {
      state,
      generation: status.generation,
      executed: status.executed,
      position: status.cursor.cycle,
      simulated_seconds: status.cursor.quanta / S3_QUANTA_PER_SEC,
      pc: cores[0].pc,
      stop_reason: this.evidence ? 'diagnostic' : stop_reason,
      stop_evidence: this.evidence,
      gdb_running: this.debuggerAttached(),
      parts,
      diagnostics: [],
      ...this.readS3Serial(status.cursor.cycle),
    };
  }
  private s3Snapshot(state: StateSnapshot['state'], stop_reason: StateSnapshot['stop_reason'] = null) {
    return this.publish(this.readS3Snapshot(state, stop_reason));
  }
  observe() {
    if (this.s3) {
      return this.s3Snapshot(this.debuggerAttached() ? 'Paused' : (this.lastSnapshot?.state ?? 'Ready'));
    }
    if (this.target) return this.publish(this.core.call('state'));
  }
  private stopEvidence(diagnostic: StopEvidence['diagnostic']): StopEvidence {
    // Only attribute a reset to a matching transition, not a stale reset register or a PC alone.
    let reset: StopEvidence['reset'];
    if (diagnostic.access === 'Fetch') {
      try {
        const { output_end, output_first } = this.core.call<{ output_first: number; output_end: number }>(
          'machine',
        );
        const { events } = this.core.call<{
          events: {
            cursor: { cycle: number; quanta: number };
            event: { kind: string; mask: number; cause: number };
          }[];
        }>('outputs', { from: Math.max(output_first, output_end - 32) });
        const hit = events
          .reverse()
          .find(
            ({ cursor, event }) =>
              event.kind === 'reset' &&
              cursor.cycle === diagnostic.cycle &&
              cursor.quanta === diagnostic.quanta &&
              (event.mask & (1 << diagnostic.core_id)) !== 0,
          );
        if (hit) reset = { kind: 'reset', mask: hit.event.mask, cause: hit.event.cause };
      } catch {
        /* Optional transition history unavailable: retain the original diagnostic. */
      }
    }
    const prefix =
      reset?.cause === 7 ? 'TIMG0 watchdog reset' : reset ? `CPU reset (cause ${reset.cause})` : '';
    const missingRom =
      reset &&
      this.s3 &&
      this.s3.boot_mode !== 'flash_boot' &&
      !this.s3.rom_sha256 &&
      diagnostic.pc === 0x40000400;
    const summary = missingRom
      ? `${prefix} · RAM ELF has no boot ROM at the reset vector. Check watchdog setup or the boot image.`
      : `${prefix ? prefix + ' · ' : ''}Core ${diagnostic.core_id}: ${diagnostic.cause} at 0x${diagnostic.pc.toString(16)}`;
    return { summary, diagnostic, reset };
  }
  private stepS3Raw(run: boolean, count: number) {
    const report = this.core.call<{
      before: { quanta: number };
      after: { quanta: number };
      stop: { reason: string; diagnostic?: StopEvidence['diagnostic'] };
    }>(run ? 'continue' : 'step', run ? { cycles: count } : { core_id: 0, cycles: count });
    this.evidence = report.stop.diagnostic ? this.stopEvidence(report.stop.diagnostic) : undefined;
    return report;
  }
  private adaptSlice(maxCap: number, sliceMs: number, limitedByPacing: boolean) {
    if (limitedByPacing && sliceMs <= 6) return;
    if (sliceMs < 2.2) this.adaptiveSlice = Math.min(maxCap, Math.round(this.adaptiveSlice * 1.8));
    else if (sliceMs < 4.5) this.adaptiveSlice = Math.min(maxCap, Math.round(this.adaptiveSlice * 1.25));
    else if (sliceMs > 6.5)
      this.adaptiveSlice = Math.max(MIN_SLICE, Math.round(this.adaptiveSlice * Math.max(0.4, 5 / sliceMs)));
  }
  private scheduleS3(start: number) {
    // Yield to input and debugger tasks even at Max. A chain of setTimeout(0)
    // incurs browser timer clamping; microtasks would starve the worker inbox.
    if (this.speedTarget !== 'max') {
      const aheadMs = (-this.simCreditSec * 1000) / this.speedTarget - (performance.now() - start);
      if (aheadMs > -1) {
        this.timer = setTimeout(this.tick, Math.min(FRAME_MS, Math.ceil(4 + aheadMs)));
        return;
      }
    }
    if (typeof setImmediate === 'function') {
      this.immediate = setImmediate(this.tick);
    } else {
      if (!this.wake) {
        const channel = new MessageChannel();
        this.wake = channel;
        channel.port1.onmessage = () => {
          if (this.wake === channel) this.tick();
        };
      }
      this.wake.port2.postMessage(null);
    }
  }
  private tickS3(start: number) {
    for (let i = 0; i < 4; i++) {
      if (this.speedTarget !== 'max' && this.simCreditSec <= 0) break;
      const budget =
        this.speedTarget === 'max'
          ? MAX_S3_SLICE
          : Math.max(1, Math.round(this.simCreditSec * this.posPerSimSec));
      const sliceStart = performance.now();
      const { before, after, stop } = this.stepS3Raw(true, Math.min(this.adaptiveSlice, budget));
      const now = performance.now();
      // Charge only this grant, never the elapsed time since the last published view.
      if (this.speedTarget !== 'max') this.simCreditSec -= (after.quanta - before.quanta) / S3_QUANTA_PER_SEC;
      this.adaptSlice(MAX_S3_SLICE, now - sliceStart, budget < this.adaptiveSlice);
      const stopped = stop.reason !== 'budget';
      if (
        stopped ||
        now >= this.nextPresentationMs ||
        after.quanta / S3_QUANTA_PER_SEC - this.lastSnapshot!.simulated_seconds >= S3_CAPTURE_INTERVAL_SEC
      ) {
        const s = this.readS3Snapshot(stopped ? 'Paused' : 'Running', stop.reason);
        this.recordSample(now, s);
        if (stopped) {
          this.stop();
          this.resetPacing();
        } else this.scheduleS3(start);
        this.publish(s);
        return;
      }
      if (now - start >= WORK_BUDGET_MS) break;
    }
    this.scheduleS3(start);
  }
  private tick = () => {
    this.timer = undefined;
    this.immediate = undefined;
    if (this.debuggerAttached()) return this.stop();
    try {
      const frameStart = performance.now();
      const dtSec =
        this.lastTickWallMs == null
          ? FRAME_MS / 1000
          : Math.min(0.1, Math.max(this.s3 ? 0 : 0.001, (frameStart - this.lastTickWallMs) / 1000));
      this.lastTickWallMs = frameStart;
      if (this.speedTarget !== 'max') {
        const maxCredit = Math.max(0.02, 0.05 * this.speedTarget);
        this.simCreditSec = Math.min(maxCredit, this.simCreditSec + dtSec * this.speedTarget);
        if (!this.s3 && this.simCreditSec <= 1e-6) {
          if (this.lastSnapshot && this.lastSnapshot.state === 'Running') {
            this.recordSample(frameStart, this.lastSnapshot);
            this.publish({ ...this.lastSnapshot, uart_tx: [], diagnostics: [], soft_warnings: [] });
          }
          this.timer = setTimeout(this.tick, FRAME_MS);
          return;
        }
      }
      if (this.s3) return this.tickS3(frameStart);
      const maxCap = MAX_ARM_SLICE;
      let merged: StateSnapshot | undefined;
      let prevSim = this.lastSnapshot?.simulated_seconds ?? 0;
      for (let i = 0; i < 4; i++) {
        let req = Math.min(maxCap, this.adaptiveSlice);
        let limitedByPacing = false;
        if (this.speedTarget !== 'max') {
          const est = Math.max(64, Math.round(this.simCreditSec * this.execPerSimSec));
          if (est < req) {
            req = est;
            limitedByPacing = true;
          }
        }
        const sliceStart = performance.now();
        const positions =
          this.speedTarget === 'max'
            ? Math.min(MAX_ARM_POS, Math.max(100_000, req * 8))
            : Math.max(256, Math.min(MAX_ARM_POS, Math.round(this.simCreditSec * this.posPerSimSec)));
        const events = Math.min(MAX_ARM_EVENTS, Math.max(16_384, req));
        const next = this.core.call<StateSnapshot>('step_slice', {
          instructions: req,
          positions,
          events,
          interactive: true,
        });
        const sliceMs = performance.now() - sliceStart;
        const simDelta = Math.max(0, next.simulated_seconds - prevSim);
        prevSim = next.simulated_seconds;
        if (this.speedTarget !== 'max') this.simCreditSec -= simDelta;
        this.adaptSlice(maxCap, sliceMs, limitedByPacing);
        merged = mergeSnapshots(merged, next);
        if (next.state !== 'Running') break;
        if (this.speedTarget !== 'max' && this.simCreditSec <= 0) break;
        if (performance.now() - frameStart >= WORK_BUDGET_MS) break;
      }
      const frameEnd = performance.now();
      if (merged) {
        this.recordSample(frameEnd, merged);
        const s = this.publish(merged);
        if (s.state === 'Running') {
          const delay = Math.max(4, Math.round(FRAME_MS - (frameEnd - frameStart)));
          this.timer = setTimeout(this.tick, delay);
        } else this.resetPacing();
      }
    } catch (e) {
      this.stop();
      this.resetPacing();
      this.releaseSignals(undefined, 'Execution failed');
      this.emit({ type: 'error', error: String(e) });
    }
  };
  dispatch(op: string, args: Record<string, unknown> = {}, owner: object = this): unknown {
    if (
      this.debuggerAttached() &&
      ['load', 'reload', 'resume', 'run', 'pause', 'step', 'reset', 'transcript_load'].includes(op)
    )
      throw Error('GDB controls execution; detach to use canvas controls.');
    switch (op) {
      case 'signals_start': {
        if (this.lease) throw Error('Signal capture already active');
        if (!this.lastSnapshot || args.generation !== this.lastSnapshot.generation)
          throw Error('Session changed');
        if (this.debuggerAttached()) throw Error('GDB controls execution');
        if (!Array.isArray(args.pins)) throw Error('Expected pin list');
        const data = this.core.call<SignalBatch>('signals_start', {
          pins: args.pins,
          uart: args.uart === true,
        });
        const token = ++this.nextLease;
        this.lease = { token, generation: data.generation, owner };
        return { ...data, initial: true, token };
      }
      case 'signals_stop':
        if (!this.lease || this.lease.token !== args.token) return;
        if (this.lease.owner !== owner) throw Error('Only the capture owner can stop');
        this.flushSignals('Stopped');
        return;
      case 'set_speed': {
        this.speedTarget = normalizeSpeed(args.target);
        this.simCreditSec = 0;
        this.lastTickWallMs = performance.now();
        this.refreshControls();
        return { target_speed: this.speedTarget };
      }
      case 'register_part_wasm':
        return this.registerPartPlugin(wasmBytes(args.wasm_base64), args.source_name as string | undefined);
      case 'unregister_part_plugin':
        return this.unregisterPartPlugin(String(args.id));
      case 'import_board':
      case 'register_chip':
      case 'unregister_chip':
      case 'describe':
      case 'input.eth_rx':
      case 'observe.eth_tx':
      case 'breakpoint':
      case 'validate_board':
      case 'transcript_export':
        return this.core.call(op, args);
      case 'inspect':
        if (args.kind === 'memory' || args.kind === 'flash_map') {
          const point = this.lastSnapshot;
          if (this.debuggerAttached()) throw Error('GDB controls execution. Detach before reading memory.');
          if (point?.state === 'Running') throw Error('Pause the board before reading memory.');
          if (!point || point.generation !== args.generation || point.position !== args.position)
            throw Error('Session changed. Read again.');
        }
        if (this.s3 && args.kind === 'core_registers')
          return this.core.call('read_regs', { core_id: args.core_id });
        return this.core.call(op, args);
      case 'flash': {
        const point = this.lastSnapshot;
        if (!point || point.generation !== args.generation || point.position !== args.position)
          throw Error('Session changed. Reopen the Flash map.');
        if (this.debuggerAttached() || point.state === 'Running')
          throw Error('Pause the board and detach GDB first.');
        if (args.action === 'export') return this.core.call(op, args);
        if (this.lease) throw Error('Stop signal capture before replacing Flash.');
        if (this.staged) throw Error('Apply or revert pending wiring first.');
        const next = this.core.call<StateSnapshot | LoadResponse>(op, args);
        this.stop();
        this.resetPacing();
        this.frames.clear();
        this.frameChecksums.clear();
        this.evidence = undefined;
        if ('boot_mode' in next) {
          this.s3UsbTxCursor = 0;
          try {
            this.core.call('input_usb_serial_attach', { attached: true });
          } catch {}
          this.lastLoad = next;
          this.emit({ type: 'loaded', load: next });
          return this.s3Snapshot('Ready');
        }
        return this.publish(next as StateSnapshot);
      }
      case 'reload': {
        if (!this.request) throw Error('Load firmware first');
        const request = this.staged
          ? {
              ...this.request,
              board: this.staged,
              use_reference_board: this.staged.use_reference_board ?? true,
            }
          : this.request;
        return this.dispatch('load', request);
      }
      case 'load': {
        const circuit = args.board as CircuitDelta | undefined;
        if (args.use_reference_board === undefined && circuit?.use_reference_board === false)
          args = { ...args, use_reference_board: false };
        if (args.batch_size === undefined && !('boot_mode' in args)) args = { ...args, batch_size: 16384 };
        if (this.s3 && this.lastSnapshot?.state === 'Running') this.observe();
        this.releaseSignals(undefined, 'Firmware changed');
        const r = this.core.call<LoadResponse>(op, args);
        this.stop();
        this.resetPacing();
        this.s3UsbTxCursor = 0;
        if ('boot_mode' in r) {
          try {
            this.core.call('input_usb_serial_attach', { attached: true });
          } catch {}
        } else {
          // Use the kernel's image identity (also used for replay), not the editor filename.
          r.firmware_sha256 = this.core.call<{ firmware_sha256: string }>(
            'transcript_export',
          ).firmware_sha256;
        }
        this.posPerSimSec = 'boot_mode' in r ? 80_000_000 : 16_000_000;
        this.execPerSimSec = 'boot_mode' in r ? 80_000_000 : 16_000_000;
        this.request = args;
        this.lastSnapshot = undefined;
        this.evidence = undefined;
        this.staged = undefined;
        this.frames.clear();
        this.frameChecksums.clear();
        this.target = r.target;
        this.lastLoad = r;
        this.emit({ type: 'loaded', load: r });
        this.observe();
        return r;
      }
      case 'resume':
      case 'run': {
        if (op === 'run' && this.staged) this.dispatch('reload');
        this.stop();
        this.resetPacing();
        const s = this.s3 ? this.s3Snapshot('Running') : this.publish(this.core.call('resume'));
        const now = performance.now();
        this.lastTickWallMs = now;
        this.recordSample(now, s);
        this.timer = setTimeout(this.tick, 0);
        return s;
      }
      case 'step':
      case 'pause':
      case 'reset':
      case 'transcript_load': {
        if (op === 'reset' && this.s3?.boot_mode === 'flash_boot') {
          const point = this.lastSnapshot;
          return this.dispatch('flash', {
            action: 'reset',
            generation: point?.generation,
            position: point?.position,
          });
        }
        if (op === 'reset' || op === 'transcript_load') this.releaseSignals(undefined, 'Session changed');
        if (this.s3 && op !== 'transcript_load') {
          this.stop();
          this.resetPacing();
          if (op === 'reset') {
            this.dispatch('load', this.request);
            return this.s3Snapshot('Ready');
          }
          if (op === 'step') {
            const { stop } = this.stepS3Raw(false, Math.max(1, Number(args.count ?? 1)));
            return this.s3Snapshot('Paused', stop.reason);
          }
          this.core.call('pause');
          return this.s3Snapshot('Paused');
        }
        const result = this.core.call<StateSnapshot>(op === 'step' ? 'step_inst' : op, args);
        this.stop();
        this.resetPacing();
        if (op === 'reset' || op === 'transcript_load') {
          this.frames.clear();
          this.frameChecksums.clear();
        }
        if (op === 'transcript_load') {
          // Transcript v1 stores a resolved circuit. Match the kernel's reference-board
          // rule rather than inheriting the board that was active before replay.
          const board = (args.bundle as { board: Board }).board;
          const use_reference_board = board.parts.some((p) => p.locked === true);
          this.request = { ...this.request, board, use_reference_board };
          this.staged = undefined;
        }
        return this.publish(result);
      }
      case 'input': {
        const r = this.core.call(op, args);
        // An input can turn a certified polling loop into ordinary execution.
        // Preserve pacing credit, but do not reuse a million-instruction slice.
        this.adaptiveSlice = Math.min(this.adaptiveSlice, 4096);
        this.observe();
        return r;
      }
      case 'frame':
        return this.frames.get(String(args.part)) ?? null;
      default:
        throw Error('Unknown host method: ' + op);
    }
  }
}
