import {
  RpcHost,
  wasmBase64,
  type RpcRequest,
  type HostMessage,
  type Target,
  type CircuitDelta,
  type Layout,
  type CircuitDocument,
} from '@boardecho/protocol';
export class BrowserWorkerHost extends RpcHost {
  // A file restore is local to the tab until the user explicitly saves the circuit.
  restored?: CircuitDocument;
  private worker = new Worker(new URL('./kernel.worker.ts', import.meta.url), { type: 'module' });
  private demo = '';
  constructor() {
    super({ mode: 'browser-worker', workspace: false, gdbServer: false, customBuild: false });
    this.worker.onmessage = (e) => this.receive(e.data);
    this.worker.onerror = (e) => this.closed(e.message);
    this.worker.postMessage({ base: new URL('kernel/', document.baseURI).href });
  }
  protected send(m: RpcRequest) {
    this.worker.postMessage(m);
  }
  // Looking up a candidate never redirects saves until its firmware loads.
  setDemo = (id: string) => {
    this.demo = id;
    this.restored = undefined;
  };
  private key(target: Target, demo: string) {
    return demo ? `twinbench:demo:${demo}:${target}` : `twinbench:${target}`;
  }
  override saveCircuit = async (
    board: CircuitDelta,
    layout: Layout,
    target = this.lastLoad?.target ?? 'stm32f429zi',
  ) => {
    const key = this.key(target, this.demo);
    const r = await this.validateBoard(target, board);
    if (!r.ok) throw Error(r.errors.join('; '));
    localStorage.setItem(key, JSON.stringify({ target, board, layout }));
    await this.rpc('save_circuit', { target, board, layout });
    if (this.restored?.target === target) this.restored = undefined;
  };
  circuit(target: Target, demo = ''): CircuitDocument | null {
    return JSON.parse(localStorage.getItem(this.key(target, demo)) ?? 'null');
  }
  dispose() {
    this.worker.terminate();
    this.closed('Worker closed');
  }
}
export class LocalBridgeHost extends RpcHost {
  private constructor(
    private ws: WebSocket,
    private token: string,
  ) {
    super({ mode: 'local-bridge', workspace: true, gdbServer: false, customBuild: true });
    ws.onmessage = (e) => {
      const m = JSON.parse(e.data, (_, v) =>
        v && typeof v === 'object' && Object.keys(v).length === 1 && typeof v.base64 === 'string'
          ? Uint8Array.from(atob(v.base64), (c) => c.charCodeAt(0))
          : v,
      );
      this.receive(m as HostMessage);
      this.events.dispatchEvent(new CustomEvent('message', { detail: m }));
    };
    ws.onclose = () => {
      this.closed('Local bridge disconnected');
    };
  }
  events = new EventTarget();
  static async connect(token: string) {
    const u = new URL('/ws', location.href);
    u.protocol = 'ws:';
    u.searchParams.set('token', token);
    const ws = new WebSocket(u);
    const host = new LocalBridgeHost(ws, token);
    await new Promise<void>((ok, fail) => {
      ws.onopen = () => ok();
      ws.onerror = () => fail(Error('Cannot connect to the local bridge. Open the URL printed by the CLI.'));
    });
    return host;
  }
  override registerPartPlugin = (bytes: Uint8Array, name?: string) =>
    this.api<import('@boardecho/protocol').PartRegistration>('parts/register', 'POST', {
      wasm_base64: wasmBase64(bytes),
      source_name: name,
      save_to_workspace: true,
    });
  override unregisterPartPlugin = (id: string) =>
    this.api<{ ok: true; id: string }>('parts/' + encodeURIComponent(id), 'DELETE');
  override importBoard = (toml: string, sourceName?: string) =>
    this.api<import('@boardecho/protocol').BoardPackResponse>('boards/import', 'POST', {
      toml,
      source_name: sourceName,
    });
  override registerChip = (toml: string, sourceName?: string) =>
    this.api<import('@boardecho/protocol').RegisterChipResponse>('chips/register', 'POST', {
      toml,
      source_name: sourceName,
      save_to_workspace: true,
    });
  protected send(m: RpcRequest) {
    this.ws.send(JSON.stringify(m));
  }
  async api<T>(path: string, method = 'GET', data?: unknown): Promise<T> {
    const r = await fetch('/api/' + path, {
      method,
      headers: { Authorization: 'Bearer ' + this.token, 'Content-Type': 'application/json' },
      body: data === undefined ? undefined : JSON.stringify(data),
    });
    const value = await r.json();
    if (!r.ok) throw Error(value.error);
    return value;
  }
  dispose() {
    this.ws.close();
  }
}
