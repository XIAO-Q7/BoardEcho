import { rm } from 'node:fs/promises';
import { resolve } from 'node:path';
import { MessageChannel, Worker, receiveMessageOnPort } from 'node:worker_threads';
import { GdbRspTcpBridge, prepareProcessors } from '@boardecho/protocol/node';
import type { SessionCore, Frame, PartRegistration } from '@boardecho/protocol';

// The execution clock is still owned by KernelSession. Only the reactor transport changes.
export class NativeBoard implements SessionCore {
  private readonly signal = new Int32Array(new SharedArrayBuffer(4));
  private readonly io: Worker;
  private readonly port;
  private response = Buffer.alloc(0);
  private gdb?: GdbRspTcpBridge;
  private failed?: Error;
  readonly partPlugins = {
    registerWasm: async (bytes: Uint8Array, source?: string) => {
      if (bytes.length > 8 * 1024 * 1024) throw Error('Part module exceeds 8 MiB');
      return this.call<PartRegistration>('register_wasm_part', {
        module_base64: Buffer.from(bytes).toString('base64'),
        source_name: source,
      });
    },
    unregister: (id: string) => this.call<{ ok: true; id: string }>('unregister_part_plugin', { id }),
  };
  private constructor(
    executable: string,
    private root: string,
  ) {
    const { port1, port2 } = new MessageChannel();
    this.port = port1;
    this.io = new Worker(new URL('./board-io.js', import.meta.url), {
      workerData: { executable: resolve(executable), root, signal: this.signal, port: port2 },
      transferList: [port2],
      execArgv: [],
    });
    this.io.on('error', (e) => {
      this.failed = Error(String(e));
    });
    this.io.on('exit', () => {
      this.failed ??= Error('Native board worker stopped');
    });
    this.io.unref();
  }
  static async create(executable: string) {
    const root = await prepareProcessors();
    let board: NativeBoard | undefined;
    try {
      board = new NativeBoard(executable, root);
      board.exchange(0);
      if (board.response.toString() !== 'boardecho-board/1')
        throw Error('Incompatible native board protocol');
      return board;
    } catch (e) {
      if (board) await board.dispose();
      else await rm(root, { recursive: true, force: true });
      throw e;
    }
  }
  private exchange(op: number, body: Uint8Array = new Uint8Array()): number {
    if (this.failed) throw this.failed;
    if (body.length > 64 * 1024 * 1024) throw Error('Board request too large');
    const request = Buffer.alloc(5 + body.length);
    request[0] = op;
    request.writeUInt32LE(body.length, 1);
    request.set(body, 5);
    this.port.postMessage(request, [request.buffer]);
    const timeout = Atomics.wait(this.signal, 0, 0, op === 0 ? 5000 : 30000) === 'timed-out';
    const message = receiveMessageOnPort(this.port)?.message;
    // A broken transport cannot be retried: the original command may have taken effect.
    if (timeout || !message || message.error || Atomics.compareExchange(this.signal, 0, 1, 0) !== 1) {
      this.failed = Error(
        message?.error || (timeout ? 'Native board timed out' : 'Native board disconnected'),
      );
      this.port.postMessage(null);
      throw this.failed;
    }
    this.response = Buffer.from(message.bytes);
    if (message.rc < 0) throw Error(JSON.parse(this.response.toString()).error);
    return message.rc;
  }
  call<T = unknown>(op: string, args: object = {}): T {
    this.exchange(1, Buffer.from(JSON.stringify({ ...args, op })));
    return JSON.parse(this.response.toString());
  }
  frame(part: string): Frame | null {
    if (!this.exchange(2, Buffer.from(part))) return null;
    const width = this.response.readUInt32LE(),
      height = this.response.readUInt32LE(4);
    if (width * height * 3 !== this.response.length - 8) throw Error('Invalid RGB frame');
    return { part, width, height, rgb: new Uint8Array(this.response.subarray(8)) };
  }
  packet(payload: Uint8Array) {
    return this.exchange(3, payload);
  }
  reply() {
    return new Uint8Array(this.response);
  }
  poll(budget = 256) {
    const b = Buffer.alloc(4);
    b.writeUInt32LE(budget);
    return this.exchange(4, b);
  }
  interrupt() {
    return this.exchange(5);
  }
  async startGdbTcpServer(port = 3333) {
    if (this.gdb) throw Error('GDB already started');
    return (this.gdb = await new GdbRspTcpBridge(this).listen(port));
  }
  async dispose() {
    try {
      await this.gdb?.close();
    } finally {
      this.failed = Error('Native board closed');
      if (this.io.threadId !== -1)
        await new Promise<void>((ok) => {
          const cancel = setTimeout(() => void this.io.terminate(), 1500);
          this.io.once('exit', () => {
            clearTimeout(cancel);
            ok();
          });
          this.port.postMessage(null);
        });
      this.port.close();
      await rm(this.root, { recursive: true, force: true });
    }
  }
}
