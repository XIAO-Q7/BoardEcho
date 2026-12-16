// Pipe owner. KernelSession and the RSP bridge issue one synchronous request at a time.
import { spawn } from 'node:child_process';
import { workerData, type MessagePort } from 'node:worker_threads';
const {
  port,
  executable,
  root,
  signal,
}: { port: MessagePort; executable: string; root: string; signal: Int32Array } = workerData;
const child = spawn(executable, ['--stdio'], { cwd: root, stdio: ['pipe', 'pipe', 'inherit'] });
let pending = false,
  closed = false;
function wake() {
  Atomics.store(signal, 0, 1);
  Atomics.notify(signal, 0);
}
function close(reason?: Error) {
  if (closed) return;
  closed = true;
  if (reason) {
    port.postMessage({ error: reason.message });
    Atomics.store(signal, 0, -1);
    Atomics.notify(signal, 0);
  }
  child.kill();
  port.close();
}
child.on('error', close);
child.stdin.on('error', close);
child.stdout.on('error', close);
child.once('exit', () => close(new Error('Native board exited. Restart the local bridge.')));
port.on('close', () => close());
port.on('message', (request: Uint8Array | null) => {
  if (request === null) {
    close();
    return;
  }
  if (pending || closed) {
    close(new Error('Unexpected board request'));
    return;
  }
  pending = true;
  child.stdin.write(request);
});
const header = Buffer.alloc(8);
let used = 0,
  result: Buffer | undefined;
child.stdout.on('data', (chunk: Buffer) => {
  let pos = 0;
  while (pos < chunk.length) {
    if (!pending) {
      close(new Error('Unexpected native output'));
      return;
    }
    if (!result) {
      const n = chunk.copy(header, used, pos, pos + 8 - used);
      used += n;
      pos += n;
      if (used < 8) return;
      const len = header.readUInt32LE(4);
      if (len > 64 * 1024 * 1024) {
        close(new Error('Oversized native response'));
        return;
      }
      result = Buffer.alloc(len);
      used = 0;
    }
    const n = chunk.copy(result, used, pos);
    used += n;
    pos += n;
    if (used === result.length) {
      port.postMessage({ rc: header.readInt32LE(), bytes: result }, [result.buffer as ArrayBuffer]);
      pending = false;
      result = undefined;
      used = 0;
      wake();
    }
  }
});
