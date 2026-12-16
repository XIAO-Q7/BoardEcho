import { existsSync, readFileSync } from 'node:fs';
import { relative } from 'node:path';
import {
  KernelSession,
  wasmBytes,
  isEsp32S3Board,
  type DescribeResponse,
  type CircuitDelta,
  type Esp32S3Settings,
  type HostCapabilities,
  type HostMessage,
  type Layout,
  type RpcRequest,
  type Target,
} from '@boardecho/protocol';
import { GdbRspTcpBridge, WasiKernelNode } from '@boardecho/protocol/node';
import { Workspace, s3RamElfLoad } from '@boardecho/protocol/workspace';

export class Controller {
  readonly session: KernelSession;

  readonly workspace?: Workspace;
  target: Target;
  firmware?: string;
  private bridge?: GdbRspTcpBridge;
  private serverQueue = Promise.resolve();
  private reloadPending = false;

  private constructor(
    private kernel: WasiKernelNode,
    root: string | undefined,
    defaultBoard: Target,
    private s3Settings: (defaults?: Partial<Esp32S3Settings>) => Esp32S3Settings,
    private emit: (message: HostMessage) => void,
  ) {
    this.workspace = root ? new Workspace(root, kernel) : undefined;

    this.target = defaultBoard;
    this.session = new KernelSession(kernel, emit, () => !!this.bridge?.attached);
  }
  static async create(
    vendor: string,
    root: string | undefined,
    board: Target,
    s3Settings: (defaults?: Partial<Esp32S3Settings>) => Esp32S3Settings,
    emit: (message: HostMessage) => void,
  ) {
    const kernel = await WasiKernelNode.create(vendor);
    try {
      const c = new Controller(kernel, root, board, s3Settings, emit);
      await c.workspace?.registerWorkspaceParts();
      c.workspace?.registerWorkspaceChips();
      c.target = c.workspace?.config(board).board ?? board;
      return c;
    } catch (error) {
      await kernel.dispose();
      throw error;
    }
  }
  boardMeta(target = this.target) {
    return this.kernel
      .call<DescribeResponse>('describe', { catalog: true })
      .boards.find((b) => b.id === target);
  }
  isS3(target = this.target) {
    return isEsp32S3Board(this.boardMeta(target) ?? target);
  }
  private settingsFor(target: Target) {
    const b = this.boardMeta(target);
    return this.s3Settings(b?.dynamic ? { executionMode: b.execution_mode, openeth: b.openeth } : undefined);
  }
  get capabilities(): HostCapabilities {
    return {
      mode: 'vscode',
      esp32s3: this.settingsFor(this.target),
      workspace: !!this.workspace,
      customBuild: false,
      gdbServer: !!this.bridge,
      gdbAttached: !!this.bridge?.attached,
      gdbEndpoint: this.bridge ? '127.0.0.1:' + this.bridge.port : undefined,
    };
  }
  configuredFirmware() {
    const path = this.workspace?.config().firmwarePath;
    return path ? this.workspace!.path(path) : undefined;
  }
  readCircuit(target: Target) {
    const doc = this.workspace?.circuit();
    return doc?.target === target ? { ...doc, layout: this.workspace!.layout() } : null;
  }
  loadFile(file: string, target = this.target, persist = false) {
    const ws = this.workspace;
    // Never bypass the workspace's containment checks when reading a rebuilt file.
    const rel = ws && relative(ws.root, file);
    if (ws && rel !== undefined) file = ws.path(rel);
    if (!/\.(elf|hex|bin)$/i.test(file)) throw Error('Select an ELF, HEX or BIN firmware file.');
    const cfg = ws?.config(target);
    const image = readFileSync(file).toString('base64');
    const settings = this.settingsFor(target);
    const args = this.isS3(target)
      ? {
          ...s3RamElfLoad(
            image,
            {
              execution_mode: settings.executionMode,
              openeth: settings.openeth,
              openeth_mac: settings.openeth ? cfg?.openeth_mac : undefined,
            },
            target,
          ),
          board: this.readCircuit(target)?.board,
        }
      : {
          target,
          firmware_base64: image,
          board: this.readCircuit(target)?.board,
          load_addr: cfg?.loadAddr,
        };
    this.session.dispatch('load', args);
    this.firmware = file;
    this.target = target;
    if (persist && ws && cfg) ws.saveConfig({ ...cfg, board: target, firmwarePath: rel! });
  }
  reload(file: string) {
    if (file !== (this.firmware ?? this.configuredFirmware())) return;
    if (this.bridge?.attached) this.reloadPending = true;
    else this.loadFile(file);
  }
  // Serialize listen/close so simultaneous commands cannot create competing listeners.
  server(port: number, toggle = false) {
    const work = this.serverQueue.then(async () => {
      if (this.bridge && toggle) {
        await this.bridge.close();
        this.bridge = undefined;
      } else if (!this.bridge) {
        const bridge = await new GdbRspTcpBridge(this.kernel).listen(port, '127.0.0.1');
        this.bridge = bridge;
        bridge.onStateTick = () => this.session.observe();
        bridge.onGdbStatus = () => {
          this.emit({ type: 'capabilities', capabilities: this.capabilities });
          if (bridge.attached) {
            this.session.releaseSignals(undefined, 'Debugger attached');
            this.session.stop();
          } else if (this.reloadPending) {
            this.reloadPending = false;
            try {
              this.reload(this.firmware ?? this.configuredFirmware()!);
            } catch (e) {
              this.emit({ type: 'error', error: String(e) });
            }
          }
        };
      }
      this.emit({ type: 'capabilities', capabilities: this.capabilities });
    });
    this.serverQueue = work.catch(() => {});
    return work;
  }
  dispatch({ op, args }: RpcRequest): unknown {
    switch (op) {
      case 'describe':
        return this.kernel.call('describe', { catalog: true });
      case 'register_part_wasm': {
        const bytes = wasmBytes(args.wasm_base64);
        return this.session.registerPartPlugin(bytes, args.source_name as string | undefined).then((r) => {
          try {
            this.workspace?.atomic('parts/' + r.part.type + '.part.wasm', bytes);
          } catch (e) {
            this.session.unregisterPartPlugin(r.part.type);
            throw e;
          }
          return r;
        });
      }
      case 'unregister_part_plugin':
        return this.session.unregisterPartPlugin(String(args.id));
      case 'register_chip': {
        const r = this.session.registerChip(args.toml as string, args.source_name as string | undefined);
        this.workspace?.atomic('chips/' + r.board.id + '.chip.toml', args.toml as string);
        return r;
      }
      case 'ready':
        this.session.releaseSignals();
        this.emit({ type: 'capabilities', capabilities: this.capabilities });
        if (this.session.lastLoad) this.emit({ type: 'loaded', load: this.session.lastLoad });
        this.session.observe();
        for (const frame of this.session.frames.values()) this.emit({ type: 'frame', frame });
        return this.target;
      case 'read_circuit':
        return this.readCircuit(args.target as Target);
      case 'select_board': {
        const t = args.target;
        if (
          typeof t !== 'string' ||
          !this.kernel
            .call<import('@boardecho/protocol').DescribeResponse>('describe', { catalog: true })
            .boards.some((b) => b.id === t)
        )
          throw Error('Unknown target board');
        const file = this.firmware ?? this.configuredFirmware();
        if (file && existsSync(file)) this.loadFile(file, t, true);
        else {
          this.workspace?.saveConfig({ ...this.workspace.config(), board: t });
          this.target = t;
        }
        this.emit({ type: 'capabilities', capabilities: this.capabilities });
        return;
      }
      case 'save_circuit': {
        if (!this.workspace) throw Error('Open a workspace folder to save a circuit.');
        const target = (args.target ?? this.target) as Target;
        this.workspace.saveCircuit(target, args.board as CircuitDelta, args.layout as Layout);
        this.session.stageCircuit(target, args.board as CircuitDelta);
        return;
      }
      case 'load': {
        const result = this.session.dispatch(op, args);
        this.target = this.session.target!;
        this.firmware = undefined;
        return result;
      }
      default:
        return this.session.dispatch(op, args);
    }
  }
  async dispose() {
    await this.serverQueue;
    this.reloadPending = false;
    this.session.stop();
    await this.bridge?.close();
    await this.kernel.dispose();
  }
}
