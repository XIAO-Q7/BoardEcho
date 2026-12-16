import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';

export default defineConfig({
  define: { 'process.env.NODE_ENV': '"production"' },
  plugins: [svelte()],
  build: {
    target: 'chrome120',
    outDir: 'dist/webview',
    license: { fileName: 'notices/frontend-dependencies.md' },
    lib: { entry: 'webview/src/main.ts', formats: ['es'], fileName: () => 'index.js', cssFileName: 'index' },
  },
});
