import { spawn, type ChildProcess } from 'node:child_process';
import fs from 'node:fs';
import type { KernelSession } from '@boardecho/protocol';
import { Workspace, HttpError, s3RamElfLoad, type Config } from '@boardecho/protocol/workspace';
export class Builder {
  private child?: ChildProcess;
  private timer?: NodeJS.Timeout;
  private stamp = '';
  constructor(
    private ws: Workspace,
    private session: KernelSession,
    private emit: (m: object) => void,
  ) {
    this.stamp = this.version();
    this.timer = setInterval(() => this.watch(), 600);
    this.timer.unref();
  }
  private version() {
    const cfg = this.ws.config();
    if (!cfg.firmwarePath) return '';
    const stat = fs.statSync(this.ws.path(cfg.firmwarePath), { throwIfNoEntry: false });
    return stat ? [cfg.firmwarePath, stat.mtimeMs, stat.size, stat.ino].join(':') : '';
  }
  private watch() {
    try {
      const stamp = this.version();
      if (this.child || stamp === this.stamp) return;
      this.stamp = stamp;
      if (stamp) {
        const c = this.ws.config();
        this.emit({ type: 'firmware-changed', path: c.firmwarePath });
        if (c.autoReload) this.load(c);
      }
    } catch (e) {
      this.emit({ type: 'error', error: String(e) });
    }
  }
  load(c: Config) {
    const path = this.ws.path(c.firmwarePath);
    if (!fs.statSync(path).isFile()) throw Error('Expected a firmware file');
    const image = fs.readFileSync(path).toString('base64');
    const circuit = this.ws.circuit();
    if (this.ws.isS3(c.board))
      return this.session.dispatch('load', {
        ...s3RamElfLoad(image, c, c.board),
        board: circuit?.target === c.board ? circuit.board : undefined,
      });
    return this.session.dispatch('load', {
      target: c.board,
      firmware_base64: image,
      load_addr: c.loadAddr,
      board: circuit?.target === c.board ? circuit.board : undefined,
    });
  }
  run(override?: string) {
    if (this.child) throw new HttpError(409, 'Build already running');
    const c = this.ws.config(),
      cmd = override ?? c.buildCommand;
    if (typeof cmd !== 'string' || !cmd.trim()) throw new HttpError(400, 'Set a build command first');
    const cwd = this.ws.path(c.cwd);
    if (!fs.statSync(cwd).isDirectory()) throw new HttpError(400, 'Invalid build directory');
    const child = (this.child = spawn(cmd, {
      cwd,
      shell: true,
      detached: process.platform !== 'win32',
      stdio: ['ignore', 'pipe', 'pipe'],
    }));
    for (const stream of ['stdout', 'stderr'] as const) {
      child[stream].setEncoding('utf8');
      child[stream].on('data', (text) => this.emit({ type: 'build-log', stream, text }));
    }
    let error: string | undefined;
    child.on('error', (e) => {
      error = e.message;
    });
    child.once('close', (code, signal) => {
      this.child = undefined;
      let firmwareLoaded = false;
      try {
        this.stamp = this.version();
        if (code === 0 && c.firmwarePath && fs.existsSync(this.ws.path(c.firmwarePath))) {
          this.load(c);
          firmwareLoaded = true;
        }
      } catch (e) {
        error = String(e);
      }
      this.emit({ type: 'build-exit', code, signal, firmwareLoaded, error });
    });
  }
  cancel() {
    const pid = this.child?.pid;
    if (!pid) return;
    const kill = (signal: NodeJS.Signals) => {
      try {
        process.kill(process.platform === 'win32' ? pid : -pid, signal);
      } catch {
        /* already exited */
      }
    };
    kill('SIGTERM');
    setTimeout(() => kill('SIGKILL'), 500).unref();
  }
  dispose() {
    clearInterval(this.timer);
    this.cancel();
  }
}
