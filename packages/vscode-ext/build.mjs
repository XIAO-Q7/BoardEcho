import { build } from 'esbuild';
import { cp, rm } from 'node:fs/promises';
await rm('dist', { recursive: true, force: true });
await build({
  entryPoints: ['src/extension.ts'],
  outfile: 'dist/extension.js',
  bundle: true,
  platform: 'node',
  mainFields: ['module', 'main'],
  target: 'node20',
  format: 'cjs',
  external: ['vscode'],
  // The bundled host supplies its installed kernel directory explicitly.
  define: { 'import.meta.url': 'undefined' },
});
await cp('../../vendor/kernel', 'dist/kernel', { recursive: true });
for (const file of ['LICENSE', 'LICENSE-DOCS.txt', 'LICENSING.md', 'NOTICE']) {
  await cp(`../../${file}`, `dist/notices/${file}`);
}
await cp('../../LICENSE', 'LICENSE.txt');
for (const notice of ['WASI-shim-APACHE', 'WASI-shim-MIT']) {
  await cp(`../web-app/public/notices/${notice}`, `dist/notices/${notice}`);
}
await cp(
  new URL('LICENSE.md', import.meta.resolve('jsonc-parser/package.json')),
  'dist/notices/jsonc-parser-LICENSE.md',
);
