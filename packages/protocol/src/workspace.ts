import { isEsp32S3Board, type BoardPackResponse } from './types.js';
import fs from 'node:fs';
import path from 'node:path';
import { randomUUID } from 'node:crypto';
import type { Target, CircuitDelta, Layout, Esp32S3LoadOptions } from './types.js';
import type { SessionCore } from './core.js';
export class HttpError extends Error {
  constructor(
    public status: number,
    message: string,
  ) {
    super(message);
  }
}
export function s3RamElfLoad(
  base64: string,
  { execution_mode, openeth, openeth_mac }: Esp32S3LoadOptions,
  target: Target = 'esp32s3',
) {
  return {
    target,
    boot_mode: 'ram_elf',
    elf: { base64 },
    execution_mode,
    openeth,
    openeth_mac,
  } as const;
}
export interface Config extends Esp32S3LoadOptions {
  circuitPath?: string;
  board: Target;
  buildCommand: string;
  cwd: string;
  firmwarePath: string;
  loadAddr?: number | string;
  autoReload: boolean;
}
const defaults: Config = {
  board: 'stm32f429zi',
  buildCommand: '',
  cwd: '.',
  firmwarePath: '',
  autoReload: true,
};
export class Workspace {
  root: string;
  constructor(
    root: string,
    private kernel: SessionCore,
  ) {
    this.root = fs.realpathSync(root);
    if (!fs.statSync(this.root).isDirectory()) throw Error('Expected a workspace directory');
  }
  /** Reject symlinks even when dangling, and check every existing ancestor before creating files. */
  path(rel: string, root = this.root) {
    if (
      typeof rel !== 'string' ||
      rel.includes('\0') ||
      path.isAbsolute(rel) ||
      rel.split(/[\\/]/).includes('..')
    )
      throw new HttpError(403, 'Path outside workspace');
    const p = path.resolve(root, rel);
    for (let dir = p; ; dir = path.dirname(dir)) {
      const st = fs.lstatSync(dir, { throwIfNoEntry: false });
      if (st) {
        if (st.isSymbolicLink()) throw new HttpError(403, 'Symlinks are not accessible');
        const real = fs.realpathSync(dir);
        if (real !== root && !real.startsWith(root + path.sep))
          throw new HttpError(403, 'Path outside workspace');
      }
      if (dir === root) break;
    }
    return p;
  }
  partPluginFiles() {
    return this.packFiles('part');
  }
  async registerWorkspaceParts(warn: (s: string) => void = console.warn) {
    for (const rel of this.partPluginFiles())
      try {
        const file = this.path(rel);
        if (fs.statSync(file).size > 8 * 1024 * 1024) throw Error('part exceeds 8 MiB');
        await this.kernel.partPlugins.registerWasm(fs.readFileSync(file), rel);
      } catch (e) {
        warn(rel + ': ' + String(e));
      }
  }
  chipPackFiles() {
    return this.packFiles('chip');
  }
  boardPackFiles() {
    return this.packFiles('board');
  }
  private packFiles(kind: 'chip' | 'board' | 'part'): string[] {
    const found: string[] = [];
    for (const dir of kind === 'part' ? ['', 'parts', 'plugins'] : ['', kind + 's']) {
      const entry = fs.lstatSync(path.join(this.root, dir), { throwIfNoEntry: false });
      if (!entry?.isDirectory() || entry.isSymbolicLink()) continue;
      for (const f of fs.readdirSync(this.path(dir), { withFileTypes: true })) {
        if (f.isFile() && f.name.endsWith(kind === 'part' ? '.part.wasm' : '.' + kind + '.toml'))
          found.push(path.join(dir, f.name));
      }
    }
    return found.sort();
  }
  registerWorkspaceChips(warn: (s: string) => void = console.warn) {
    for (const rel of this.chipPackFiles()) {
      try {
        const file = this.path(rel);
        if (fs.statSync(file).size > 262144) throw Error('pack exceeds 256 KiB');
        this.kernel.call('register_chip', { toml: fs.readFileSync(file, 'utf8'), source_name: rel });
      } catch (e) {
        warn(rel + ': ' + String(e));
      }
    }
    this.boardPacks.clear();
    for (const rel of this.boardPackFiles()) {
      try {
        const file = this.path(rel);
        if (fs.statSync(file).size > 262144) throw Error('pack exceeds 256 KiB');
        const b = this.kernel.call<BoardPackResponse>('import_board', {
          toml: fs.readFileSync(file, 'utf8'),
          source_name: rel,
        });
        this.boardPacks.set(b.id, b);
      } catch (e) {
        warn(rel + ': ' + String(e));
      }
    }
  }
  readonly boardPacks = new Map<string, BoardPackResponse>();
  isS3(id: string) {
    return isEsp32S3Board(
      id,
      this.kernel.call<import('./types.js').DescribeResponse>('describe', { catalog: true }).boards,
    );
  }
  hasBoard(id: unknown): id is string {
    return this.kernel
      .call<import('./types.js').DescribeResponse>('describe', { catalog: true })
      .boards.some((b) => b.id === id);
  }
  read<T>(rel: string, fallback: T): T {
    const p = this.path(rel);
    return fs.existsSync(p) ? JSON.parse(fs.readFileSync(p, 'utf8')) : fallback;
  }
  // Do not split a legacy project across two manifests or silently migrate it on save.
  private projectName() {
    for (const suffix of ['.json', '.circuit.json']) {
      for (const name of ['boardecho', 'twinbench']) {
        if (fs.existsSync(this.path(name + suffix))) return name;
      }
    }
    return 'boardecho';
  }
  configPath() {
    return this.projectName() + '.json';
  }
  layoutPath() {
    return path.join('.' + this.projectName(), 'layout.json');
  }
  config(defaultBoard: Target = defaults.board) {
    return { ...defaults, board: defaultBoard, ...this.read<Partial<Config>>(this.configPath(), {}) };
  }
  circuitPath(cfg = this.config()) {
    const rel = cfg.circuitPath ?? this.projectName() + '.circuit.json';
    const file = path.relative(this.root, this.path(rel));
    if (
      !file.endsWith('.json') ||
      ['boardecho', 'twinbench'].some(
        (name) => file === name + '.json' || file === path.join('.' + name, 'layout.json'),
      ) ||
      (cfg.firmwarePath && this.path(file) === this.path(cfg.firmwarePath))
    )
      throw new HttpError(400, 'Choose a distinct circuit JSON file');
    return file;
  }
  circuit() {
    return this.read<{ target: Target; board: CircuitDelta; layout?: Layout } | null>(
      this.circuitPath(),
      null,
    );
  }
  layout() {
    return this.read<Layout>(this.layoutPath(), this.circuit()?.layout ?? {});
  }
  private stage(rel: string, content: string | Uint8Array) {
    const dst = this.path(rel);
    const st = fs.statSync(dst, { throwIfNoEntry: false });
    if (st && !st.isFile()) throw new HttpError(400, 'Expected regular file');
    fs.mkdirSync(path.dirname(dst), { recursive: true });
    const tmp = path.join(path.dirname(dst), '.tb-' + randomUUID());
    try {
      fs.writeFileSync(tmp, content, { flag: 'wx', mode: st?.mode ?? 0o600 });
    } catch (e) {
      fs.rmSync(tmp, { force: true });
      throw e;
    }
    return { tmp, dst };
  }
  atomic(rel: string, content: string | Uint8Array) {
    const { tmp, dst } = this.stage(rel, content);
    try {
      fs.renameSync(tmp, dst);
    } finally {
      fs.rmSync(tmp, { force: true });
    }
  }
  saveConfig(cfg: Config) {
    if (
      !this.hasBoard(cfg.board) ||
      typeof cfg.buildCommand !== 'string' ||
      typeof cfg.autoReload !== 'boolean'
    )
      throw new HttpError(400, 'Invalid build configuration');
    this.path(cfg.cwd);
    this.path(cfg.firmwarePath);
    this.circuitPath(cfg);
    this.atomic(this.configPath(), JSON.stringify(cfg, null, 2) + '\n');
  }
  saveCircuit(target: Target, board: CircuitDelta, layout: Layout) {
    const r = this.kernel.call<{ ok: boolean; errors: string[] }>('validate_board', {
      target,
      board,
      use_reference_board: board?.use_reference_board ?? true,
    });
    if (!r.ok) throw new HttpError(400, r.errors.join('; '));
    if (
      !board ||
      !layout ||
      Array.isArray(layout) ||
      typeof layout !== 'object' ||
      Object.values(layout).some((v) => !Number.isFinite(v?.x) || !Number.isFinite(v?.y))
    )
      throw new HttpError(400, 'Invalid circuit or layout');
    // Both new files exist before either rename. A hard link preserves the exact
    // previous layout if replacing the circuit fails (including its file mode).
    const json = (x: unknown) => JSON.stringify(x, null, 2) + '\n';
    const circuit = this.stage(this.circuitPath(), json({ target, board }));
    try {
      const next = this.stage(this.layoutPath(), json(layout)),
        backup = next.tmp + '.old';
      try {
        const previous = fs.existsSync(next.dst);
        if (previous) fs.linkSync(next.dst, backup);
        fs.renameSync(next.tmp, next.dst);
        try {
          fs.renameSync(circuit.tmp, circuit.dst);
        } catch (e) {
          if (previous) fs.renameSync(backup, next.dst);
          else fs.unlinkSync(next.dst);
          throw e;
        }
      } finally {
        fs.rmSync(backup, { force: true });
        fs.rmSync(next.tmp, { force: true });
      }
    } finally {
      fs.rmSync(circuit.tmp, { force: true });
    }
  }
  tree() {
    const result: string[] = [];
    const walk = (dir: string, depth: number) => {
      if (depth > 32 || result.length >= 10000) return;
      for (const d of fs.readdirSync(this.path(dir), { withFileTypes: true })) {
        if (d.isSymbolicLink() || ['.git', 'node_modules', '.twinbench', '.boardecho'].includes(d.name)) continue;
        const rel = path.join(dir, d.name);
        if (d.isDirectory()) walk(rel, depth + 1);
        else if (d.isFile()) result.push(rel);
        if (result.length >= 10000) break;
      }
    };
    walk('', 0);
    return result.sort();
  }
}
