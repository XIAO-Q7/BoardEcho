#!/usr/bin/env node
import http from 'node:http';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { randomBytes, timingSafeEqual } from 'node:crypto';
import { parseArgs } from 'node:util';
import { once } from 'node:events';
import { spawn } from 'node:child_process';
import { WebSocketServer, WebSocket } from 'ws';
import {
  KernelSession,
  wasmBytes,
  type RpcRequest,
  type Target,
  type CircuitDelta,
  type Layout,
} from '@boardecho/protocol';
import { HttpError, Workspace, type Config } from '@boardecho/protocol/workspace';
import { Builder } from './build.js';
const { values: o } = parseArgs({
  options: {
    help: { type: 'boolean', short: 'h' },
    'board-bin': { type: 'string' },
    wasm: { type: 'boolean' },
    workspace: { type: 'string', default: '.' },
    host: { type: 'string', default: '127.0.0.1' },
    port: { type: 'string', default: '4173' },
    'gdb-port': { type: 'string', default: '3333' },
    'no-gdb': { type: 'boolean' },
    static: { type: 'string' },
    token: { type: 'string' },
    'no-open': { type: 'boolean' },
  },
});
if (o.help) {
  console.log(`Usage: boardecho-workbench [options]

  --board-bin FILE    Trusted native boardecho-board executable (BOARDECHO_BOARD_BIN)
  --wasm              Use the portable single-board engine, including .part.wasm plugins
  --workspace DIR   Open a workspace directory (default: .)
  --host HOST       Loopback only: 127.0.0.1 or localhost (default: 127.0.0.1)
  --port PORT       HTTP port (default: 4173; 0 picks a free port)
  --gdb-port PORT   GDB port (default: 3333; 0 picks a free port)
  --no-gdb          Disable the GDB server
  --static DIR      Serve web app files from DIR instead of the built app
  --token TOKEN     Use TOKEN instead of generating a workspace access token
  --no-open         Print the URL without opening a browser
  -h, --help        Show this help and exit`);
  process.exit(0);
}
if (!['127.0.0.1', 'localhost'].includes(o.host)) throw Error('Use a loopback host');
const token = o.token ?? randomBytes(32).toString('hex');
if (!token) throw Error('Token cannot be empty');
const port = (v: string) => {
  if (!/^\d+$/.test(v) || +v > 65535) throw Error('Invalid port');
  return +v;
};
const { WasiKernelNode } = await import('@boardecho/protocol/node');
if (o.wasm && o['board-bin']) throw Error('Choose --wasm or --board-bin, not both');
const executable = o.wasm ? undefined : (o['board-bin'] ?? process.env.BOARDECHO_BOARD_BIN);
const kernel = executable
  ? await (await import('./native.js')).NativeBoard.create(executable)
  : await WasiKernelNode.create();
const ws = new Workspace(o.workspace, kernel);
await ws.registerWorkspaceParts();
ws.registerWorkspaceChips();
const staticPath = o.static ?? fileURLToPath(new URL('../../web-app/dist/', import.meta.url));
const assets = fs.existsSync(staticPath) ? fs.realpathSync(staticPath) : null;
const sockets = new WebSocketServer({ noServer: true, maxPayload: 32 * 1024 * 1024 });
const encode = (m: unknown) =>
  JSON.stringify(m, (_, v) => (v instanceof Uint8Array ? { base64: Buffer.from(v).toString('base64') } : v));
function broadcast(m: object) {
  const data = encode(m);
  for (const client of sockets.clients) {
    if (client.bufferedAmount > 8 * 1024 * 1024) {
      client.terminate();
      continue;
    }
    if (client.readyState === WebSocket.OPEN) client.send(data);
  }
}
const gdb = o['no-gdb'] ? null : await kernel.startGdbTcpServer(port(o['gdb-port']));
const session = new KernelSession(kernel, broadcast, () => !!gdb?.attached);
const status = () => ({
  enabled: !!gdb,
  port: gdb?.port ?? null,
  host: '127.0.0.1',
  attached: !!gdb?.attached,
  running: !!gdb?.running,
});
const capabilities = {
  mode: 'local-bridge',
  engine: executable ? 'native' : 'wasm',
  workspace: true,
  customBuild: true,
  gdbServer: !!gdb,
  gdbAttached: false,
  gdbEndpoint: gdb ? '127.0.0.1:' + gdb.port : undefined,
};
if (gdb) {
  gdb.onStateTick = () => session.observe();
  gdb.onGdbStatus = () => {
    if (gdb.attached) {
      session.releaseSignals(undefined, 'Debugger attached');
      session.stop();
    }
    capabilities.gdbAttached = gdb.attached;
    broadcast({ type: 'capabilities', capabilities });
    broadcast({ type: 'gdb-status', gdb: status() });
  };
}
const builder = new Builder(ws, session, broadcast);
const startupConfig = ws.config();
if (startupConfig.firmwarePath && fs.existsSync(ws.path(startupConfig.firmwarePath))) {
  try {
    builder.load(startupConfig);
  } catch (e) {
    console.error('Workspace firmware: ' + String(e));
  }
}
function authorize(req: http.IncomingMessage, url: URL, api: boolean) {
  const bound = (server.address() as { port: number }).port;
  const allowed = ['localhost', '127.0.0.1'].map((h) => h + (bound === 80 ? '' : ':' + bound));
  if (
    !allowed.includes(req.headers.host ?? '') ||
    (req.headers.origin && !allowed.some((h) => req.headers.origin === 'http://' + h))
  )
    throw new HttpError(403, 'Loopback origin required');
  if (api) {
    const header = req.headers.authorization;
    const value = header?.startsWith('Bearer ') ? header.slice(7) : url.searchParams.get('token');
    const bytes = Buffer.from(value ?? ''),
      expected = Buffer.from(token);
    if (bytes.length !== expected.length || !timingSafeEqual(bytes, expected))
      throw new HttpError(401, 'Bearer token required');
  }
}
async function body(req: http.IncomingMessage) {
  const chunks: Buffer[] = [];
  let len = 0;
  for await (const chunk of req) {
    len += chunk.length;
    if (len > 32 * 1024 * 1024) throw new HttpError(413, 'Body too large');
    chunks.push(Buffer.from(chunk));
  }
  return JSON.parse(Buffer.concat(chunks).toString() || '{}');
}
function save(target: Target, board: CircuitDelta, layout: Layout) {
  ws.saveCircuit(target, board, layout);
  session.stageCircuit(target, board);
}
function dispatch(q: RpcRequest, owner: object) {
  if (q.op === 'save_circuit') {
    const a = q.args;
    return save(
      (a.target ?? session.target ?? ws.config().board) as Target,
      a.board as CircuitDelta,
      a.layout as Layout,
    );
  }
  return session.dispatch(q.op, q.args, owner);
}
const server = http.createServer(async (req, res) => {
  const json = (code: number, data: unknown) => {
    res.writeHead(code, { 'content-type': 'application/json', 'cache-control': 'no-store' });
    res.end(encode(data));
  };
  try {
    const url = new URL(req.url!, 'http://localhost'),
      p = url.pathname,
      api = p.startsWith('/api/');
    authorize(req, url, api);
    res.setHeader('Server-Timing', 'boardecho-bridge');
    res.setHeader('Referrer-Policy', 'no-referrer');
    res.setHeader('X-Content-Type-Options', 'nosniff');
    if (!api) {
      if (req.method !== 'GET' && req.method !== 'HEAD') throw new HttpError(405, 'Method not allowed');
      if (!assets) throw new HttpError(404, 'Build the web app or pass --static');
      const f = ws.path(decodeURIComponent(p.slice(1)) || 'index.html', assets);
      if (!fs.statSync(f).isFile()) throw new HttpError(404, 'Not a file');
      const mime: Record<string, string> = {
        '.html': 'text/html',
        '.js': 'text/javascript',
        '.css': 'text/css',
        '.json': 'application/json',
        '.wasm': 'application/wasm',
        '.svg': 'image/svg+xml',
        '.woff2': 'font/woff2',
      };
      res.setHeader('Content-Type', mime[path.extname(f)] ?? 'application/octet-stream');
      if (req.method === 'HEAD') res.end();
      else
        fs.createReadStream(f)
          .on('error', () => res.destroy())
          .pipe(res);
      return;
    }
    const key = req.method + ' ' + p;
    let result: unknown = { ok: true };
    const describe = () => kernel.call('describe', { catalog: true });
    if (req.method === 'DELETE' && /^\/api\/parts\/[a-z0-9][a-z0-9_-]{0,47}$/.test(p)) {
      const r = session.unregisterPartPlugin(p.slice('/api/parts/'.length));
      json(200, { ...r, describe: describe() });
      return;
    }
    if (req.method === 'DELETE' && /^\/api\/chips\/[a-z0-9][a-z0-9_-]{1,47}$/.test(p)) {
      const r = session.unregisterChip(p.slice('/api/chips/'.length));
      json(200, { ...r, describe: describe() });
      return;
    }
    switch (key) {
      case 'GET /api/describe':
        result = describe();
        break;
      case 'POST /api/boards/import': {
        const b = await body(req);
        if (typeof b?.toml !== 'string' || (b.source_name !== undefined && typeof b.source_name !== 'string'))
          throw new HttpError(400, 'Expected board pack text');
        result = session.importBoard(b.toml, b.source_name);
        break;
      }
      case 'POST /api/parts/register': {
        const b = await body(req);
        if (
          !b ||
          (b.source_name !== undefined && typeof b.source_name !== 'string') ||
          (b.save_to_workspace !== undefined && typeof b.save_to_workspace !== 'boolean')
        )
          throw new HttpError(400, 'Invalid part registration');
        const bytes = wasmBytes(b.wasm_base64);
        const r = await session.registerPartPlugin(bytes, b.source_name);
        try {
          if (b.save_to_workspace) ws.atomic('parts/' + r.part.type + '.part.wasm', bytes);
        } catch (e) {
          session.unregisterPartPlugin(r.part.type);
          throw e;
        }
        result = { ...r, describe: describe() };
        break;
      }
      case 'POST /api/chips/register': {
        const b = await body(req);
        if (
          typeof b?.toml !== 'string' ||
          (b.source_name !== undefined && typeof b.source_name !== 'string') ||
          (b.save_to_workspace !== undefined && typeof b.save_to_workspace !== 'boolean')
        )
          throw new HttpError(400, 'Expected chip pack text and optional save flag');
        const r = session.registerChip(b.toml, b.source_name);
        if (b.save_to_workspace) ws.atomic('chips/' + r.board.id + '.chip.toml', b.toml);
        result = { ...r, describe: describe() };
        break;
      }
      case 'GET /api/workspace':
        result = {
          root: ws.root,
          name: path.basename(ws.root),
          config: ws.config(),
          circuit: ws.circuit(),
          layout: ws.layout(),
          board_packs: [...ws.boardPacks.values()],
          gdb: status(),
          load: session.lastLoad,
        };
        break;
      case 'GET /api/fs/tree':
        result = { files: ws.tree() };
        break;
      case 'GET /api/fs/file': {
        const f = ws.path(url.searchParams.get('path') ?? '');
        const stat = fs.statSync(f);
        if (!stat.isFile()) throw new HttpError(400, 'Expected regular file');
        if (stat.size > 32 * 1024 * 1024) throw new HttpError(413, 'File too large');
        const bin = url.searchParams.get('encoding') === 'base64';
        result = { content: fs.readFileSync(f, bin ? 'base64' : 'utf8') };
        break;
      }
      case 'PUT /api/fs/file':
      case 'POST /api/fs/create': {
        const b = await body(req);
        const f = ws.path(b.path);
        if (typeof (b.content ?? '') !== 'string') throw new HttpError(400, 'Expected text');
        if (key.startsWith('POST') && fs.existsSync(f)) throw new HttpError(409, 'File exists');
        const relative = path.relative(ws.root, f);
        if (relative === ws.configPath()) {
          ws.saveConfig({ ...ws.config(), ...JSON.parse(b.content) });
        } else if (relative === ws.circuitPath()) {
          const d = JSON.parse(b.content);
          save(d.target ?? ws.config().board, d.board, ws.layout());
        } else if (relative === ws.layoutPath()) {
          const c = ws.circuit();
          save(c?.target ?? ws.config().board, c?.board ?? {}, JSON.parse(b.content));
        } else if (['boardecho.json', 'twinbench.json'].includes(relative)) {
          throw new HttpError(409, `This workspace uses ${ws.configPath()}`);
        } else ws.atomic(relative, b.content ?? '');
        break;
      }
      case 'DELETE /api/fs/file':
        fs.unlinkSync(ws.path(url.searchParams.get('path') ?? ''));
        break;
      case 'PUT /api/config':
        ws.saveConfig({ ...ws.config(), ...(await body(req)) } as Config);
        break;
      case 'PUT /api/circuit': {
        const b = await body(req);
        save(b.target ?? ws.config().board, b.board, b.layout ?? {});
        break;
      }
      case 'POST /api/build/run': {
        const b = await body(req);
        if (
          !b ||
          typeof b !== 'object' ||
          Array.isArray(b) ||
          Object.keys(b).some((key) => key !== 'buildCommand') ||
          (b.buildCommand !== undefined && (typeof b.buildCommand !== 'string' || !b.buildCommand.trim()))
        )
          throw new HttpError(400, 'Expected {} or an object with a non-empty buildCommand string');
        builder.run(b.buildCommand);
        break;
      }
      case 'POST /api/build/cancel':
        builder.cancel();
        break;
      default:
        throw new HttpError(404, 'Unknown endpoint');
    }
    json(200, result);
  } catch (e) {
    const status =
      e instanceof HttpError ? e.status : (e as NodeJS.ErrnoException).code === 'ENOENT' ? 404 : 400;
    json(status, { error: (e as Error).message });
  }
});
server.on('upgrade', (req, socket, head) => {
  try {
    const url = new URL(req.url!, 'http://localhost');
    authorize(req, url, true);
    if (url.pathname !== '/ws') throw new HttpError(404, 'Unknown endpoint');
    sockets.handleUpgrade(req, socket, head, (s) => {
      s.on('error', () => s.terminate());
      s.send(encode({ type: 'capabilities', capabilities }));
      if (session.lastLoad) {
        s.send(encode({ type: 'loaded', load: session.lastLoad }));
        session.observe();
        for (const frame of session.frames.values()) s.send(encode({ type: 'frame', frame }));
      }
      const send = (msg: object) => {
        if (s.bufferedAmount > 8 * 1024 * 1024) {
          s.terminate();
          return;
        }
        if (s.readyState === WebSocket.OPEN) s.send(encode(msg));
      };
      s.once('close', () => {
        session.releaseSignals(s);
      });
      s.on('message', async (raw) => {
        let id: number | undefined;
        try {
          const q = JSON.parse(raw.toString());
          id = q.id;
          if (!Number.isSafeInteger(id)) throw Error('Expected RPC id');
          send({
            id,
            result: dispatch(q, s),
          });
        } catch (e) {
          send({ id, error: (e as Error).message });
        }
      });
    });
  } catch (e) {
    const code = e instanceof HttpError ? e.status : 400;
    socket.end('HTTP/1.1 ' + code + ' ' + http.STATUS_CODES[code] + '\r\nConnection: close\r\n\r\n');
  }
});
server.listen(port(o.port), '127.0.0.1');
await once(server, 'listening');
const url =
  'http://127.0.0.1:' + (server.address() as { port: number }).port + '/?token=' + encodeURIComponent(token);
console.log('BoardEcho Workbench: ' + url);
if (gdb) console.log('GDB TCP: 127.0.0.1:' + gdb.port);
if (!o['no-open']) {
  const child = spawn(process.platform === 'darwin' ? 'open' : 'xdg-open', [url], {
    stdio: 'ignore',
    detached: true,
  });
  child.on('error', () => {});
  child.unref();
}
async function close() {
  session.stop();
  builder.dispose();
  for (const s of sockets.clients) s.terminate();
  server.close();
  await kernel.dispose();
}
process.once('SIGTERM', close);
process.once('SIGINT', close);
