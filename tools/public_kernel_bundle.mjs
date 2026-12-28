// Release contract and provenance for a staged public WASI reactor.
import { existsSync, readFileSync, writeFileSync, readdirSync, mkdirSync, copyFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { execFileSync } from 'node:child_process';
import { gzipSync } from 'node:zlib';
import { createHash } from 'node:crypto';
import assert from 'node:assert/strict';
const dir = process.argv[2];
const bytes = readFileSync(join(dir, 'core.wasm')),
  mod = new WebAssembly.Module(bytes);
const names = 'alloc free resp_ptr resp_len call frame_load frame_width frame_height frame_ptr frame_len gdb_packet gdb_poll gdb_interrupt part_cb_drive_digital part_cb_arm_timer part_cb_cancel_timer'.split(' ').map(k => 'tb_' + k);
const exports = WebAssembly.Module.exports(mod);
assert.deepEqual(exports.filter(e => !['memory', '_initialize', '_start'].includes(e.name)).map(e => [e.name, e.kind]).sort(), names.map(k => [k, 'function']).sort());
assert.ok(exports.some(e => e.name === 'memory' && e.kind === 'memory'));
for (const k of ['producers', 'name']) assert.equal(WebAssembly.Module.customSections(mod, k).length, 0);
for (const imp of WebAssembly.Module.imports(mod)) {
  assert.ok(imp.module === 'wasi_snapshot_preview1' || (imp.module === 'tb_part_v1' && /^tb_part_host_(create|destroy|reset|on_digital|on_timer|on_input|snapshot|restore|view_json)$/.test(imp.name)));
  assert.doesNotMatch(imp.name, /sim_xt_sf_|softfloat/i);
}
const base = 'Processors/ARM/data/languages',
  src = 'tools/ghidra-patched/Ghidra';
const files = readdirSync(join(src, base), {
  withFileTypes: true
}).filter(f => f.isFile()).map(f => join(base, f.name)).sort();
const processors = Buffer.from(JSON.stringify(Object.fromEntries(files.map(f => [f, readFileSync(join(src, f)).toString('base64')]))));
writeFileSync(join(dir, 'processors.json'), processors);
// Use only the individually hashed, patched LX7 language files from the dependency lock.
const lock = JSON.parse(readFileSync('tools/dependencies.lock.json')).dependencies.find(d => d.xtensa_manifest_sha256);
const prefix = 'Ghidra/Processors/xtensa/data/languages/';
const xtensa = {};
const identity = createHash('sha256');
for (const path of Object.keys(lock.patched_files).filter(p => p.startsWith(prefix)).sort()) {
  const name = path.slice('Ghidra/'.length);
  assert.match(name, /^Processors\/xtensa\/data\/languages\/[\w.]+$/);
  const bytes = readFileSync(join(src, name));
  const hash = createHash('sha256').update(bytes).digest('hex');
  assert.equal(hash, lock.patched_files[path].sha256);
  identity.update(name + '\0' + hash + '\n');
  xtensa[name] = bytes.toString('base64');
}
assert.equal(identity.digest('hex'), lock.xtensa_manifest_sha256);
const s3Processors = Buffer.from(JSON.stringify(xtensa));
writeFileSync(join(dir, 'esp32s3-processors.json'), s3Processors);
mkdirSync(join(dir, 'notices'));
// Cargo's dependency graph does not include the compiler's own runtime.
const sysroot = execFileSync('rustc', ['--print', 'sysroot'], { encoding: 'utf8' }).trim();
copyFileSync(join(sysroot, 'share/doc/rust/COPYRIGHT-library.html'), join(dir, 'notices/Rust-stdlib.html.txt'));
for (const notice of ['Rust-runtime.txt', 'WASI-runtime.txt']) {
  copyFileSync(join('tools/licenses', notice), join(dir, 'notices', notice));
}
copyFileSync('tools/ghidra-patched/Ghidra/Processors/ARM/certification.manifest', join(dir,'notices','ARM-certification.manifest'));
copyFileSync('tools/ghidra-patched/Ghidra/Processors/xtensa/certification.manifest', join(dir,'notices','Xtensa-certification.manifest'));
writeFileSync(join(dir,'notices','Xtensa-modifications.txt'), 'Derived from Ghidra ' + lock.revision + '; LX7 changes: tools/patches/ghidra-xtensa-lx7.patch (see BoardEcho source).\n');
for (const [from, to] of [['LICENSE.engine', 'BoardEcho-engine-LICENSE'], ['NOTICE', 'BoardEcho-NOTICE'], ['tools/softfloat-3/COPYING.txt', 'SoftFloat-COPYING'], ['tools/icicle-emu/LICENCE-APACHE', 'Icicle-APACHE'], ['tools/icicle-emu/LICENCE-MIT', 'Icicle-MIT'], ['tools/ghidra-patched/LICENSE', 'Ghidra-LICENSE'], ['tools/ghidra-patched/NOTICE', 'Ghidra-NOTICE']]) copyFileSync(from, join(dir, 'notices', to));
// Cargo metadata includes other workspace members; restrict notices to the reactor graph.
const cargo = (...args) => execFileSync('cargo', args, {
  encoding: 'utf8',
  maxBuffer: 8 * 1024 * 1024
});
const graph = new Set(cargo('tree', '--locked', '--offline', '-p', 'boardecho-runtime', '--target', 'wasm32-wasip1', '--edges', 'normal', '--prefix', 'none', '--format', '{p}').trim().split('\n').map(line => line.split(' ').slice(0, 2).join(' ')));
assert.ok(![...graph].some(id => /^(icicle-jit|icicle-linux|cranelift-)/.test(id)), 'Private dependency in public kernel');
const metadata = JSON.parse(cargo('metadata', '--locked', '--offline', '--format-version', '1', '--filter-platform', 'wasm32-wasip1'));
const notices = [];
for (const pkg of metadata.packages) {
  if (!pkg.source || !graph.has(pkg.name + ' v' + pkg.version)) continue;
  const base = dirname(pkg.manifest_path);
  notices.push(pkg.name + ' ' + pkg.version + ' — ' + pkg.license);
  const texts = readdirSync(base, { withFileTypes: true })
    .filter(f => f.isFile() && /^(licen[sc]e|copying|notice)([._-]|$)/i.test(f.name))
    .map(f => join(base, f.name)).sort();
  if (pkg.license_file && !texts.includes(pkg.license_file)) texts.push(pkg.license_file);
  assert.ok(texts.length > 0, `Review missing licence: ${pkg.name} ${pkg.version}`);
  for (const file of texts) {
    const text = readFileSync(file, 'utf8');
    assert.ok(text.trim(), `Empty licence: ${pkg.name} ${pkg.version}`);
    notices.push(text);
  }
}
writeFileSync(join(dir, 'notices', 'Rust-dependencies.txt'), notices.join('\n\n') + '\n');
const stats = b => ({
  bytes: b.length,
  gzip_bytes: gzipSync(b, {
    level: 9
  }).length,
  sha256: createHash('sha256').update(b).digest('hex')
});
// Uncommitted trees and source archives are not identified by a base commit.
let commit = null;
if (existsSync('.git') && !execFileSync('git', ['status', '--porcelain', '--untracked-files=all']).length) {
  commit = execFileSync('git', ['rev-parse', '--verify', 'HEAD'], { encoding: 'utf8' }).trim();
}
const date = new Date(process.env.SOURCE_DATE_EPOCH ? Number(process.env.SOURCE_DATE_EPOCH) * 1000 : Date.now()).toISOString();
const manifest = {
  product_version: JSON.parse(readFileSync('package.json', 'utf8')).version,
  protocol_version: 1,
  commit,
  build_date: date,
  features: {
    public_demo: true,
    dynamic_chips: true,
    part_plugins: true,
    esp32s3_chip_packs:true,
    board_packs:true,
    jit: false,
    advanced_analysis: false,
    fork: false,
    gdb_rsp: true
  },
  boards: ['stm32f429zi', 'stm32u585ci', 'stm32h563zi', 'esp32s3'],
  optional_targets: { esp32s3: { processors: 'esp32s3-processors.json', gdb_rsp: true, language_sha256: lock.xtensa_manifest_sha256 } },
  files: {
    'esp32s3-processors.json': stats(s3Processors),
    'core.wasm': stats(bytes),
    'processors.json': stats(processors)
  }
};
writeFileSync(join(dir, 'kernel-manifest.json'), JSON.stringify(manifest, null, 2) + '\n');
