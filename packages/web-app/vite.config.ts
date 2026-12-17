import { defineConfig, type Plugin } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { readFileSync, readdirSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { join, relative } from 'node:path';
const root = fileURLToPath(new URL('../../vendor/kernel/', import.meta.url));
const files = readdirSync(root, { recursive: true, withFileTypes: true })
  .filter((f) => f.isFile())
  .map((f) => relative(root, join(f.parentPath, f.name)));
function kernel(): Plugin {
  return {
    name: 'published-kernel',
    configureServer(server) {
      server.middlewares.use('/kernel', (req, res, next) => {
        const file = req.url?.slice(1).split('?')[0];
        if (!file || !files.includes(file)) return next();
        res.setHeader(
          'content-type',
          file.endsWith('.wasm')
            ? 'application/wasm'
            : file.endsWith('.json')
              ? 'application/json'
              : 'text/plain',
        );
        res.end(readFileSync(join(root, file)));
      });
    },
    generateBundle() {
      for (const f of ['LICENSE', 'LICENSE-DOCS.txt', 'LICENSING.md', 'NOTICE']) {
        this.emitFile({ type: 'asset', fileName: `notices/${f}`, source: readFileSync(join(root, '../..', f)) });
      }
      this.emitFile({
        type: 'asset', fileName: 'notices/Monaco-ThirdPartyNotices.txt',
        source: readFileSync(join(root, '../../node_modules/monaco-editor/ThirdPartyNotices.txt')),
      });
      for (const f of files)
        this.emitFile({ type: 'asset', fileName: 'kernel/' + f, source: readFileSync(join(root, f)) });
    },
  };
}
export default defineConfig({
  base: './',
  plugins: [svelte(), kernel()],
  build: { license: { fileName: 'notices/frontend-dependencies.md' } },
  worker: { format: 'es' },
});
