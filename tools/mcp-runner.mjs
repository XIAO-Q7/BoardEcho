// Launch the same CLI a human would use. All paths are resolved by the operator or
// the server, never a tool argument. Per-run temp roots also cover WASI processors.
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdtemp, readFile, rm, stat, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { createHash } from 'node:crypto';
const cli = fileURLToPath(new URL('./experiment.mjs', import.meta.url));

export async function execute({ firmware, parts = [], plan, native, timeout, signal }) {
  const dir = await mkdtemp(join(tmpdir(), 'boardecho-mcp-'));
  try {
    const file = join(dir, 'plan.json'),
      out = join(dir, 'out');
    await writeFile(file, JSON.stringify(plan), { mode: 0o600, flag: 'wx' });
    const args = [cli, file, '--firmware', firmware, '--out', out];
    for (const file of parts) args.push('--part', file);
    if (native) args.push('--native', native);
    signal.throwIfAborted();
    const child = spawn(process.execPath, args, {
      cwd: dir,
      stdio: 'ignore',
      windowsHide: true,
      env: { TMPDIR: dir, TEMP: dir, TMP: dir, SystemRoot: process.env.SystemRoot, PATH: process.env.PATH },
    });
    const kill = () => child.kill('SIGKILL');
    const timer = setTimeout(kill, timeout);
    signal.addEventListener('abort', kill, { once: true });
    let code;
    try {
      [code] = await once(child, 'close');
    } finally {
      signal.removeEventListener('abort', kill);
      clearTimeout(timer);
    }
    signal.throwIfAborted();
    if (code === null) throw Error('Experiment interrupted or host time limit reached; no verdict');
    const path = join(out, 'report.json');
    const info = await stat(path).catch(() => null);
    if (!info) throw Error('No complete report. Check the pinned firmware, installation and backend.');
    if (info.size > 24 * 1024 * 1024) throw Error('Experiment report exceeds 24 MiB; shorten the case');
    const { engine, digest, result } = JSON.parse(await readFile(path, 'utf8'));
    const computed = createHash('sha256').update(JSON.stringify({ plan, result })).digest('hex');
    if (digest !== computed || { passed: 0, failed: 1, error: 2 }[result.status] !== code)
      throw Error('Invalid experiment receipt');
    return { engine, digest, result };
  } finally {
    await rm(dir, { recursive: true, force: true, maxRetries: 3 });
  }
}
