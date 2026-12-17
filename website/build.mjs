import { build } from 'vite';
import { readFileSync, mkdirSync, writeFileSync, copyFileSync, readdirSync } from 'node:fs';
import { resolve, join, relative, dirname, sep } from 'node:path';
import { createHash } from 'node:crypto';
import { matrix } from './catalog.mjs';
import { community } from './community.mjs';
import { home, languages, product } from './pages.mjs';
import { about } from './about.mjs';
import { manual } from './manual.mjs';

const out = resolve('dist/site');
const lab = resolve('packages/web-app/dist');
const dest = (path) => join(out, path);
function write(path, content) {
  mkdirSync(dirname(dest(path)), { recursive: true });
  writeFileSync(dest(path), content);
}
const assets = readdirSync(lab, { recursive: true, withFileTypes: true });
const allow =
  /^(index\.html|assets\/[\w.-]+\.(?:css|js|wasm|svg|woff2?)|samples\/[\w.-]+\.(?:elf|circuit\.json)|kernel\/(?:core\.wasm|[\w.-]+\.json)|(?:kernel\/)?notices\/[\w.+-]+)$/;
const files = [];
for (const a of assets) {
  if (a.isDirectory()) continue;
  const path = relative(lab, join(a.parentPath, a.name)).split(sep).join('/');
  if (!a.isFile() || !allow.test(path)) throw Error('Unexpected web output: ' + path);
  files.push(path);
}
const manifest = JSON.parse(readFileSync(join(lab, 'kernel/kernel-manifest.json'), 'utf8'));
if (manifest.product_version !== product) throw Error('Kernel version mismatch. Run npm run kernel.');
for (const [name, meta] of Object.entries(manifest.files)) {
  if (
    !files.includes('kernel/' + name) ||
    createHash('sha256')
      .update(readFileSync(join(lab, 'kernel', name)))
      .digest('hex') !== meta.sha256
  )
    throw Error('Kernel file mismatch: ' + name);
}
await build({
  configFile: false,
  publicDir: false,
  build: {
    outDir: out,
    emptyOutDir: true,
    license: { fileName: 'worker-notices.md' },
    lib: { entry: resolve('website/firmware.js'), formats: ['es'], fileName: () => 'firmware.js' },
  },
});
for (const file of files) write('lab/' + file, readFileSync(join(lab, file)));
const frames = ['spi-plasma.png', 'spi-checker.png', 'imu-level.png', 'imu-tilt.png'];
for (const asset of ['mark.svg', 'site.js', 'demo.js', ...frames]) copyFileSync('website/' + asset, dest(asset));
write('site.css', ['site', 'catalog'].map((name) => readFileSync(`website/${name}.css`, 'utf8')).join('\n'));
write(
  'index.html',
  `<!doctype html><html lang="en"><head><meta charset="utf-8"><title>BoardEcho</title><meta name="viewport" content="width=device-width,initial-scale=1"><script>
let lang;try { lang=localStorage.getItem('boardecho.site.lang') }catch{}
if(!['zh','en'].includes(lang)) lang=navigator.language.startsWith('zh')?'zh':'en';
location.replace('./'+lang+'/'+location.search+location.hash);
</script></head><body><a href="zh/" lang="zh-CN">中文</a> · <a href="en/">English</a></body></html>`,
);
for (const file of [
  'part-sdk/encoder/quadrature.c',
  'part-sdk/encoder/quadrature.part.wasm',
  'part-sdk/encoder/decoder.elf',
  'part-sdk/encoder/normal.json',
  'part-sdk/encoder/swap.json',
  'part-sdk/encoder/open.json',
  'part-sdk/encoder/case.json',
  'part-sdk/include/tb_part_v1.h',
  'part-sdk/include/tb_part_v1_wasm_shim.h',
  'part-sdk/LICENSE.headers',
  'part-sdk/MODEL-CHECKLIST.md',
  'part-sdk/build.sh',
  'examples/plugins/session-meter.mjs',
  'examples/plugins/flash-reader.mjs',
  'examples/automation/button.json',
  'examples/automation/wiring.json',
  'NOTICE',
  'LICENSE',
  'LICENSE-DOCS.txt',
  'LICENSING.md',
  'LICENSE.engine',
]) {
  write('kit/' + file, readFileSync(file));
}
for (const lang of languages) {
  write(lang + '/index.html', home(lang));
  write(lang + '/about.html', about(lang));
  write(lang + '/matrix.html', matrix(lang));
  write(lang + '/community.html', community(lang));
  manual(lang, write);
}
console.log('Website:', out, files.length, 'workbench assets');
