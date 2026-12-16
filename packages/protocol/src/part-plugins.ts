import type { PartRegistration } from './types.js';

type Fn = (...args: (number | bigint)[]) => number;
type Module = { memory: WebAssembly.Memory } & Record<string, Fn>;
type Live = { mod: Module; local: number; ctx: number };
const LIMIT = 1 << 20;
function span(mod: Module, addr: number, len: number) {
  const size = mod.memory.buffer.byteLength;
  if (
    !Number.isInteger(addr) ||
    addr < 0 ||
    !Number.isInteger(len) ||
    len < 0 ||
    len > LIMIT ||
    addr > size - len
  )
    throw Error('Invalid part memory span');
  return new Uint8Array(mod.memory.buffer, addr, len);
}
function scratch<T>(m: Module, len: number, fn: (ptr: number) => T) {
  if (len < 0 || len > LIMIT) throw Error('Part span exceeds 1 MiB');
  const p = m.tb_wasm_alloc(Math.max(1, len));
  if (!p) throw Error('Part scratch exhausted');
  try {
    span(m, p, len);
    return fn(p);
  } finally {
    m.tb_wasm_free(p);
  }
}
function output(m: Module, fn: Fn, args: number[], cap: number) {
  return scratch(m, 4, (u) => {
    const run = (p: number) => {
      span(m, u, 4).fill(255);
      const rc = fn(...args, p, cap, u);
      const used = new DataView(m.memory.buffer, u, 4).getUint32(0, true);
      if ((rc !== 0 && rc !== 1) || used > LIMIT || (rc === 0 && used > cap))
        throw Error('Invalid part output');
      return { rc, used, bytes: rc === 0 ? span(m, p, used).slice() : undefined };
    };
    return cap ? scratch(m, cap, run) : run(0);
  });
}
export function wasmBase64(bytes: Uint8Array) {
  if (bytes.length > 8 * LIMIT) throw Error('Part module exceeds 8 MiB');
  let s = '';
  for (let i = 0; i < bytes.length; i += 32768) s += String.fromCharCode(...bytes.subarray(i, i + 32768));
  return btoa(s);
}
export function wasmBytes(value: unknown) {
  if (typeof value !== 'string' || value.length > Math.ceil((8 * LIMIT) / 3) * 4)
    throw Error('Invalid part module');
  return Uint8Array.from(atob(value), (c) => c.charCodeAt(0));
}
export class PartPluginHost {
  private core!: Module;
  private mods = new Map<number, Module>();
  private ids = new Map<string, number>();
  private live = new Map<number, Live>();
  private next = 1;
  private active?: Live;
  constructor(private call: <T>(op: string, args: object) => T) {}
  attachCore(exports: WebAssembly.Exports) {
    this.core = exports as Module;
  }
  private handle() {
    if (this.next >= 0x7fffffff) throw Error('Part handle space exhausted');
    return this.next++;
  }
  async registerWasm(bytes: Uint8Array, sourceName?: string): Promise<PartRegistration> {
    if (bytes.length > 8 * LIMIT) throw Error('Part module exceeds 8 MiB');
    const data = Uint8Array.from(bytes);
    const digest = await crypto.subtle.digest('SHA-256', data);
    const sha256 = Array.from(new Uint8Array(digest), (n) => n.toString(16).padStart(2, '0')).join('');
    let mod: Module;
    const reverse = (op: string, ctx: number, ...args: (number | bigint)[]) => {
      const a = this.active;
      if (!a || a.mod !== mod || ctx !== a.ctx) return -1;
      return this.core['tb_part_cb_' + op](ctx, ...args);
    };
    const compiled = await WebAssembly.compile(data);
    const callbacks = new Set(['drive_digital', 'drive_analog', 'send_serial', 'arm_timer', 'cancel_timer']);
    for (const imp of WebAssembly.Module.imports(compiled)) {
      if (imp.module !== 'tb_host' || imp.kind !== 'function' || !callbacks.has(imp.name))
        throw Error('Unsupported part import: ' + imp.module + '.' + imp.name);
    }
    const instance = await WebAssembly.instantiate(compiled, {
      tb_host: {
        drive_digital: (c: number, p: number, v: number) => reverse('drive_digital', c, p, v),
        arm_timer: (c: number, k: number, t: bigint) => reverse('arm_timer', c, k, t),
        cancel_timer: (c: number, k: number) => reverse('cancel_timer', c, k),
        drive_analog: () => -3,
        send_serial: () => -3,
      },
    });
    mod = instance.exports as Module;
    if (
      !(mod.memory instanceof WebAssembly.Memory) ||
      [
        'tb_wasm_alloc',
        'tb_wasm_free',
        ...[
          'abi',
          'descriptor_json',
          'create',
          'destroy',
          'reset',
          'on_digital',
          'on_analog',
          'on_serial',
          'on_timer',
          'on_input',
          'snapshot',
          'restore',
          'view_json',
        ].map((s) => 'tb_part_wasm_' + s),
      ].some((s) => typeof mod[s] !== 'function') ||
      mod.tb_part_wasm_abi() !== 1
    )
      throw Error('Incompatible tb-part/1 module');
    const f = mod.tb_part_wasm_descriptor_json;
    const { used } = output(mod, f, [], 0);
    if (!used || used > 131072) throw Error('Invalid part descriptor length');
    const desc = output(mod, f, [], used);
    if (!desc.bytes || used !== desc.used) throw Error('Unstable part descriptor');
    const descriptor_json = new TextDecoder('utf-8', { fatal: true }).decode(desc.bytes);
    const plugin_handle = this.handle();
    this.mods.set(plugin_handle, mod);
    try {
      const r = this.call<PartRegistration>('register_part_plugin', {
        plugin_handle,
        descriptor_json,
        sha256,
        source_name: sourceName,
      });
      this.ids.set(r.part.type, plugin_handle);
      return r;
    } catch (e) {
      this.mods.delete(plugin_handle);
      throw e;
    }
  }
  unregister(id: string) {
    const r = this.call<{ ok: true; id: string }>('unregister_part_plugin', { id });
    this.mods.delete(this.ids.get(id)!);
    this.ids.delete(id);
    return r;
  }
  imports() {
    const protect =
      <A extends (number | bigint)[]>(f: (...args: A) => number) =>
      (...args: A) => {
        try {
          const rc = f(...args);
          return Number.isInteger(rc) && rc >= -0x80000000 && rc <= 0x7fffffff ? rc : -1;
        } catch {
          return -1;
        }
      };
    const input = (mod: Module, p: number, n: number, fn: (ptr: number) => number) => {
      const copy = span(this.core, p, n).slice();
      return scratch(mod, n, (q) => {
        span(mod, q, n).set(copy);
        return fn(q);
      });
    };
    const event = (h: number, f: (a: Live) => number) => {
      const a = this.live.get(h);
      if (!a || this.active) return -1;
      this.active = a;
      try {
        return f(a);
      } finally {
        this.active = undefined;
      }
    };
    const out = (key: string, h: number, p: number, n: number, u: number) => {
      span(this.core, u, 4);
      span(this.core, p, n);
      const a = this.live.get(h)!;
      const r = output(a.mod, a.mod['tb_part_wasm_' + key], [a.local], n);
      if (r.bytes) span(this.core, p, r.used).set(r.bytes);
      new DataView(this.core.memory.buffer, u, 4).setUint32(0, r.used, true);
      return r.rc;
    };
    return {
      tb_part_v1: {
        tb_part_host_create: protect((k: number, ctx: number, p: number, n: number) => {
          const mod = this.mods.get(k)!;
          const handle = this.handle();
          const local = input(mod, p, n, (q) => mod.tb_part_wasm_create(ctx, q, n));
          if (!Number.isInteger(local) || local <= 0 || local > 0x7fffffff) return -1;
          this.live.set(handle, { mod, local, ctx });
          return handle;
        }),
        tb_part_host_destroy: protect((h: number) => {
          const a = this.live.get(h)!;
          this.live.delete(h);
          a.mod.tb_part_wasm_destroy(a.local);
          return 0;
        }),
        tb_part_host_reset: protect((h: number, t: bigint) =>
          event(h, (a) => a.mod.tb_part_wasm_reset(a.local, t)),
        ),
        tb_part_host_on_digital: protect((h: number, t: bigint, p: number, v: number) =>
          event(h, (a) => a.mod.tb_part_wasm_on_digital(a.local, t, p, v)),
        ),
        tb_part_host_on_timer: protect((h: number, t: bigint, k: number) =>
          event(h, (a) => a.mod.tb_part_wasm_on_timer(a.local, t, k)),
        ),
        tb_part_host_on_input: protect((h: number, t: bigint, p: number, n: number) => {
          const a = this.live.get(h)!;
          return input(a.mod, p, n, (q) => event(h, () => a.mod.tb_part_wasm_on_input(a.local, t, q, n)));
        }),
        tb_part_host_restore: protect((h: number, p: number, n: number) => {
          const a = this.live.get(h)!;
          return input(a.mod, p, n, (q) => a.mod.tb_part_wasm_restore(a.local, q, n));
        }),
        tb_part_host_snapshot: protect((h: number, p: number, n: number, u: number) =>
          out('snapshot', h, p, n, u),
        ),
        tb_part_host_view_json: protect((h: number, p: number, n: number, u: number) =>
          out('view_json', h, p, n, u),
        ),
      },
    };
  }
}
