import type { PartPluginHost } from './part-plugins.js';
import type { Frame } from './types.js';
type Abi = { memory: WebAssembly.Memory } & Record<`tb_${string}`, (...args: number[]) => number>;
const encoder = new TextEncoder(),
  decoder = new TextDecoder();
export type SessionCore = Pick<WasiKernelCore, 'call' | 'frame'> & {
  partPlugins: Pick<PartPluginHost, 'registerWasm' | 'unregister'>;
};
export class WasiKernelCore {
  private readonly abi: Abi;
  constructor(
    exports: WebAssembly.Exports,
    readonly partPlugins: PartPluginHost,
  ) {
    this.abi = exports as Abi;
    partPlugins.attachCore(exports);
  }
  private send(fn: (p: number, n: number) => number, bytes: Uint8Array) {
    const p = this.abi.tb_alloc(bytes.length);
    if (!p) throw Error('Kernel request allocation failed');
    try {
      new Uint8Array(this.abi.memory.buffer, p, bytes.length).set(bytes);
      return fn(p, bytes.length);
    } finally {
      this.abi.tb_free(p, bytes.length);
    }
  }
  private copy(p: number, n: number) {
    return new Uint8Array(this.abi.memory.buffer, p, n).slice();
  }
  reply() {
    return this.copy(this.abi.tb_resp_ptr(), this.abi.tb_resp_len());
  }
  private check(rc: number) {
    if (rc < 0) {
      const body = decoder.decode(this.reply());
      throw Error(JSON.parse(body).error ?? body);
    }
    return rc;
  }
  call<T = unknown>(op: string, args: object = {}): T {
    this.check(this.send(this.abi.tb_call, encoder.encode(JSON.stringify({ ...args, op }))));
    return JSON.parse(decoder.decode(this.reply()));
  }
  frame(part: string): Frame | null {
    if (!this.check(this.send(this.abi.tb_frame_load, encoder.encode(part)))) return null;
    return {
      part,
      width: this.abi.tb_frame_width(),
      height: this.abi.tb_frame_height(),
      rgb: this.copy(this.abi.tb_frame_ptr(), this.abi.tb_frame_len()),
    };
  }
  packet(payload: Uint8Array) {
    return this.check(this.send(this.abi.tb_gdb_packet, payload));
  }
  poll(budget = 256) {
    return this.check(this.abi.tb_gdb_poll(budget));
  }
  interrupt() {
    return this.check(this.abi.tb_gdb_interrupt());
  }
}
