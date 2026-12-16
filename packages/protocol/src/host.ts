import { wasmBase64 } from './part-plugins.js';
import { busDecoder, type SignalBatch, type SignalSource } from './signals.js';
import type {
  WorkbenchHost,
  FlashChange,
  FlashMedia,
  FlashPoint,
  HostCapabilities,
  DescribeResponse,
  Target,
  CircuitDelta,
  Layout,
  LoadRequest,
  LoadResponse,
  ValidateBoardResponse,
  StateSnapshot,
  Frame,
  Input,
  Receipt,
  InspectRequest,
  Inspections,
  BreakpointRequest,
  TranscriptBundle,
  SpeedTarget,
} from './types.js';
import type { SessionEvent } from './session.js';
export type RpcRequest = { id: number; op: string; args: Record<string, unknown> };
export type RpcReply = { id: number; result?: unknown; error?: string };
export type HostMessage = RpcReply | SessionEvent | { type: 'capabilities'; capabilities: HostCapabilities };
class Signal<T> {
  listeners = new Set<(x: T) => void>();
  on = (cb: (x: T) => void) => {
    this.listeners.add(cb);
    return () => {
      this.listeners.delete(cb);
    };
  };
  emit(x: T) {
    for (const cb of this.listeners) cb(x);
  }
}
export abstract class RpcHost implements WorkbenchHost {
  private n = 0;
  private pending = new Map<number, { ok: (x: unknown) => void; fail: (e: Error) => void }>();
  private states = new Signal<StateSnapshot>();
  private frames = new Signal<Frame>();
  private traces = new Signal<SignalBatch>();
  private frameCache = new Map<string, Frame>();
  private errors = new Signal<string>();
  private caps = new Signal<HostCapabilities>();
  readonly loads = new Signal<LoadResponse>();
  lastLoad?: LoadResponse;
  lastState?: StateSnapshot;
  constructor(public capabilities: HostCapabilities) {}
  protected abstract send(message: RpcRequest): void;
  protected closed(message: string) {
    this.capabilities = { ...this.capabilities, disconnected: true };
    this.caps.emit(this.capabilities);
    for (const p of this.pending.values()) p.fail(Error(message));
    this.pending.clear();
    this.errors.emit(message);
  }
  protected receive(m: HostMessage) {
    if ('id' in m) {
      const p = this.pending.get(m.id);
      if (!p) return;
      this.pending.delete(m.id);
      if (m.error) p.fail(Error(m.error));
      else p.ok(m.result);
      return;
    }
    switch (m.type) {
      case 'signals':
        this.traces.emit(m.batch);
        break;
      case 'state':
        if (this.lastLoad && m.target !== this.lastLoad.target) return;
        if (m.state.generation < (this.lastState?.generation ?? this.lastLoad?.generation ?? 0)) return;
        if (this.lastState && this.lastState.generation !== m.state.generation) this.frameCache.clear();
        this.lastState = m.state;
        this.states.emit(m.state);
        break;
      case 'loaded':
        this.lastState = undefined;
        this.frameCache.clear();
        this.lastLoad = m.load;
        this.loads.emit(m.load);
        break;
      case 'frame':
        if (m.frame.generation !== undefined && m.frame.generation !== this.lastState?.generation) return;
        this.frameCache.set(m.frame.part, m.frame);
        this.frames.emit(m.frame);
        break;
      case 'error':
        this.errors.emit(m.error);
        break;
      case 'capabilities':
        this.capabilities = m.capabilities;
        this.caps.emit(m.capabilities);
    }
  }
  protected rpc<T>(op: string, args: object = {}): Promise<T> {
    if (this.capabilities.disconnected)
      return Promise.reject(Error('Connection lost. Reconnect before controlling the board.'));
    const id = ++this.n;
    return new Promise((ok, fail) => {
      this.pending.set(id, { ok: (v) => ok(v as T), fail });
      try {
        this.send({ id, op, args: JSON.parse(JSON.stringify(args)) });
      } catch (e) {
        this.pending.delete(id);
        fail(e);
      }
    });
  }
  describe = () => this.rpc<DescribeResponse>('describe', { catalog: true });
  subscribeSignals: SignalSource['subscribe'] = async (options, listener) => {
    const point = this.lastState;
    if (!point) throw Error('Load firmware first');
    const bus = options.bus;
    if (bus) {
      const lanes = [bus.clock, bus.data];
      if (bus.kind === 'spi') lanes.push(bus.select);
      if (
        !['spi', 'i2c'].includes(bus.kind) ||
        (bus.kind === 'spi' && ![0, 1, 2, 3].includes(bus.mode)) ||
        new Set(lanes).size !== lanes.length ||
        lanes.some((id) => !options.pins.includes(id))
      )
        throw Error('Select distinct captured pins for the bus');
    }
    const decode = bus && busDecoder({ ...bus });
    const receive = (b: SignalBatch) => listener(decode ? decode(b) : b);
    const first = await this.rpc<SignalBatch>('signals_start', { ...options, generation: point.generation });
    const token = first.token;
    let latest = first;
    let done = false;
    const detach = () => {
      done = true;
      off();
      uncap();
    };
    const off = this.traces.on((batch) => {
      if (done || batch.token !== token || batch.generation !== first.generation) return;
      latest = batch;
      if (batch.ended) detach();
      receive(batch);
    });
    const uncap = this.caps.on((c) => {
      if (c.disconnected && !done) {
        detach();
        receive({ ...latest, initial: false, events: [], ended: 'Disconnected' });
      }
    });
    const stop = async () => {
      if (done) return;
      try {
        await this.rpc('signals_stop', { token });
      } finally {
        detach();
      }
    };
    if (this.capabilities.disconnected || this.lastState?.generation !== first.generation) {
      await stop();
      throw Error('Session changed during capture start');
    }
    try {
      receive(first);
    } catch (e) {
      await stop();
      throw e;
    }
    return stop;
  };
  registerPartPlugin = (bytes: Uint8Array, sourceName?: string) =>
    this.rpc<import('./types.js').PartRegistration>('register_part_wasm', {
      wasm_base64: wasmBase64(bytes),
      source_name: sourceName,
    });
  unregisterPartPlugin = (id: string) => this.rpc<{ ok: true; id: string }>('unregister_part_plugin', { id });
  registerChip = (toml: string, sourceName?: string) =>
    this.rpc<import('./types.js').RegisterChipResponse>('register_chip', { toml, source_name: sourceName });
  importBoard = (toml: string, sourceName?: string) =>
    this.rpc<import('./types.js').BoardPackResponse>('import_board', { toml, source_name: sourceName });
  unregisterChip = (id: string) => this.rpc<{ ok: true; id: string }>('unregister_chip', { id });
  validateBoard = (
    target: Target,
    board: CircuitDelta,
    use_reference_board = board.use_reference_board ?? true,
  ) => this.rpc<ValidateBoardResponse>('validate_board', { target, board, use_reference_board });
  load = (req: LoadRequest) => this.rpc<LoadResponse>('load', req);
  run = () => this.rpc<StateSnapshot>('run');
  resume = () => this.rpc<StateSnapshot>('resume');
  reload = () => this.rpc<LoadResponse>('reload');
  pause = () => this.rpc<StateSnapshot>('pause');
  reset = () => this.rpc<StateSnapshot>('reset');
  exportFlash = ({ generation, position }: FlashPoint) =>
    this.rpc<FlashMedia>('flash', { action: 'export', generation, position });
  applyFlash = ({ generation, position }: FlashPoint, change: FlashChange) =>
    this.rpc<StateSnapshot>('flash', { ...change, generation, position });
  step = (count = 1) => this.rpc<StateSnapshot>('step', { count });
  setSpeed = (target: SpeedTarget) => this.rpc<{ target_speed: SpeedTarget }>('set_speed', { target });
  sendInput = (input: Input) => this.rpc<Receipt>('input', input);
  inspect = <R extends InspectRequest>(r: R) => this.rpc<Inspections[R['kind']]>('inspect', r);
  breakpoint = (r: BreakpointRequest) => this.rpc<{ breakpoints: number[] }>('breakpoint', r);
  exportTranscript = () => this.rpc<TranscriptBundle>('transcript_export');
  loadTranscript = (bundle: TranscriptBundle, force = false) =>
    this.rpc<void>('transcript_load', { bundle, force });
  getFrame = (part: string) => this.rpc<Frame | null>('frame', { part });
  saveCircuit = (board: CircuitDelta, layout: Layout, target?: Target) =>
    this.rpc<void>('save_circuit', { board, layout, target });
  onState = (cb: (s: StateSnapshot) => void) => {
    if (this.lastState) cb(this.lastState);
    return this.states.on(cb);
  };
  onFrame = (cb: (f: Frame) => void) => {
    this.frameCache.forEach(cb);
    return this.frames.on(cb);
  };
  onError = this.errors.on;
  onCapabilities = (cb: (c: HostCapabilities) => void) => {
    cb(this.capabilities);
    return this.caps.on(cb);
  };
}
