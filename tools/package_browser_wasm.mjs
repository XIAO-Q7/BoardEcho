// Package a linked browser kernel, not a relocatable object or customer firmware.
// Usage: node tools/package_browser_wasm.mjs input.wasm output.wasm
import { readFileSync, writeFileSync } from 'node:fs';
import { gzipSync } from 'node:zlib';
import { createHash } from 'node:crypto';
import { pathToFileURL } from 'node:url';

const discard = new Set(['name', 'producers', 'sourceMappingURL', 'external_debug_info']);

export function packageKernel(bytes) {
  // The engine checks the standard sections; reject invalid input rather than repairing it.
  const before = new WebAssembly.Module(bytes);
  const parts = [bytes.subarray(0, 8)], removed = [];
  let pos = 8;
  function u32(limit) {
    let value = 0;
    for (let shift = 0; shift <= 28 && pos < limit; shift += 7) {
      const b = bytes[pos++];
      if (shift === 28 && b > 15) break;
      value += (b & 127) * 2 ** shift;
      if (b < 128) return value;
    }
    throw Error('Invalid WASM section length');
  }
  while (pos < bytes.length) {
    const start = pos, id = bytes[pos++], size = u32(bytes.length), end = pos + size;
    if (end > bytes.length) throw Error('Truncated WASM section');
    let remove = false;
    if (id === 0) {
      const len = u32(end);
      if (pos + len > end) throw Error('Truncated custom section name');
      const name = new TextDecoder('utf-8', { fatal: true }).decode(bytes.subarray(pos, pos + len));
      if (name === 'linking' || name.startsWith('reloc.')) throw Error('Expected a final linked module');
      remove = discard.has(name) || name.startsWith('.debug_') || name.startsWith('.zdebug_');
      if (remove) removed.push({ name, sectionBytes: end - start });
    }
    // Copy all surviving sections verbatim, including licences and unknown metadata.
    if (!remove) parts.push(bytes.subarray(start, end));
    pos = end;
  }
  const output = Buffer.concat(parts), after = new WebAssembly.Module(output);
  for (const key of ['imports', 'exports']) {
    const abi = WebAssembly.Module[key];
    if (JSON.stringify(abi(before)) !== JSON.stringify(abi(after))) throw Error(`Changed ${key}`);
  }
  return { output, removed };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  if (process.argv.length !== 4) throw Error('Usage: node tools/package_browser_wasm.mjs INPUT OUTPUT (new file)');
  const bytes = readFileSync(process.argv[2]);
  const { output, removed } = packageKernel(bytes);
  // Exclusive creation also protects same-file, hard-link and symlink inputs.
  writeFileSync(process.argv[3], output, { flag: 'wx' });
  const stats = b => ({ bytes: b.length, gzip9: gzipSync(b, { level: 9 }).length,
    sha256: createHash('sha256').update(b).digest('hex') });
  console.log(JSON.stringify({ input: stats(bytes), output: stats(output), removed }, null, 2));
}
