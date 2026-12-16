import { createServer, type Socket } from 'node:net';
import { once } from 'node:events';
import type { WasiKernelCore } from './core.js';
const checksum = (b: Uint8Array) =>
  b
    .reduce((s, v) => (s + v) & 255, 0)
    .toString(16)
    .padStart(2, '0');
function frame(bytes: Uint8Array) {
  const wire: number[] = [];
  for (const b of bytes) {
    if ([35, 36, 42, 125].includes(b)) wire.push(125, b ^ 32);
    else wire.push(b);
  }
  return Buffer.concat([
    Buffer.from('$'),
    Buffer.from(wire),
    Buffer.from('#' + checksum(Uint8Array.from(wire))),
  ]);
}
export class GdbRspTcpBridge {
  private server = createServer((s) => this.accept(s));
  private socket?: Socket;
  private task?: NodeJS.Immediate;
  private lastTick = 0;
  attached = false;
  running = false;
  port = 0;
  onStateTick = () => {};
  onGdbStatus: (status: { attached: boolean; running: boolean; port: number }) => void = () => {};
  private statusChanged() {
    this.onGdbStatus({ attached: this.attached, running: this.running, port: this.port });
  }
  constructor(private core: Pick<WasiKernelCore, 'call' | 'packet' | 'reply' | 'poll' | 'interrupt'>) {}
  async listen(port = 3333, host = '127.0.0.1') {
    if (host !== '127.0.0.1' && host !== 'localhost') throw Error('GDB requires loopback');
    this.server.listen(port, host);
    await once(this.server, 'listening');
    this.port = (this.server.address() as { port: number }).port;
    return this;
  }
  private accept(s: Socket) {
    s.on('error', () => s.destroy());
    if (this.socket) {
      s.end();
      return;
    }
    try {
      this.core.call('gdb_attach');
    } catch {
      s.end();
      return;
    }
    this.socket = s;
    this.attached = true;
    s.setNoDelay(true);
    this.statusChanged();
    this.onStateTick();
    let buffer = Buffer.alloc(0),
      acks = true,
      last: Buffer = Buffer.alloc(0);
    const stop = () => {
      if (this.task) clearImmediate(this.task);
      this.task = undefined;
      this.running = false;
    };
    const send = () => {
      last = frame(this.core.reply());
      s.write(last);
    };
    const tick = () => {
      try {
        this.task = undefined;
        if (!this.running || s.destroyed) return;
        if (this.core.poll(256) === 1) {
          send();
          stop();
          this.statusChanged();
          this.onStateTick();
          return;
        }
        if (Date.now() - this.lastTick >= 50) {
          this.lastTick = Date.now();
          this.onStateTick();
        }
        this.task = setImmediate(tick);
      } catch {
        s.destroy();
      }
    };
    s.on('close', () => {
      stop();
      this.socket = undefined;
      this.attached = false;
      this.core.call('gdb_detach');
      this.statusChanged();
      this.onStateTick();
    });
    s.on('data', (chunk: Buffer) => {
      try {
        buffer = Buffer.concat([buffer, chunk]);
        if (buffer.length > 1024 * 1024) throw Error('Oversized RSP packet');
        while (buffer.length) {
          if (buffer[0] !== 36) {
            const b = buffer[0];
            buffer = buffer.subarray(1);
            if (b === 45 && acks && last.length) s.write(last);
            if (b === 3 && this.core.interrupt() === 1) {
              send();
              stop();
              this.statusChanged();
              this.onStateTick();
            }
            continue;
          }
          const end = buffer.indexOf(35, 1);
          if (end < 0 || buffer.length < end + 3) return;
          const wire = buffer.subarray(1, end),
            sum = buffer.toString('ascii', end + 1, end + 3);
          buffer = buffer.subarray(end + 3);
          if (checksum(wire) !== sum.toLowerCase()) {
            if (acks) s.write('-');
            continue;
          }
          const plain: number[] = [];
          for (let i = 0; i < wire.length; i++) {
            if (wire[i] === 125 && i + 1 === wire.length) throw Error('Truncated RSP escape');
            plain.push(wire[i] === 125 ? wire[++i] ^ 32 : wire[i]);
          }
          if (acks) s.write('+');
          const req = Buffer.from(plain),
            rc = this.core.packet(wire[0] === 0x58 ? wire : req);
          if (rc === 1 || (rc === 3 && this.core.reply().length)) send();
          if (rc === 1 && /^(s|vCont;s)/.test(req.toString())) this.onStateTick();
          if (req.toString() === 'QStartNoAckMode' && Buffer.from(this.core.reply()).toString() === 'OK')
            acks = false;
          if (rc === 2 && !this.running) {
            this.running = true;
            this.statusChanged();
            this.task = setImmediate(tick);
          }
          if (rc === 3) {
            stop();
            s.end();
            return;
          }
        }
      } catch {
        s.destroy();
      }
    });
  }
  async close() {
    // server.close can finish before the socket's close event runs. That event
    // still owns the final detach and state read, so keep the reactor alive.
    const socket = this.socket;
    const detached = socket && new Promise<void>((resolve) => socket.once('close', () => resolve()));
    socket?.destroy();
    if (this.server.listening)
      await new Promise<void>((resolve, reject) => this.server.close((e) => (e ? reject(e) : resolve())));
    await detached;
  }
}
