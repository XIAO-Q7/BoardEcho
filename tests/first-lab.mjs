import assert from 'node:assert/strict';
import { mkdir } from 'node:fs/promises';
import { preview } from 'vite';
import { launchBrowser } from './browser.mjs';
import { firstLab } from './e2e-beta.mjs';

await mkdir('test-results', { recursive: true });
const server = await preview({
  root: 'packages/web-app',
  configFile: false,
  build: { outDir: process.env.BOARDECHO_TEST_WEB || 'dist' },
  preview: { host: '127.0.0.1', port: 0 },
});
try {
  const browser = await launchBrowser();
  try {
    const page = await browser.newPage();
    const errors = [];
    page.on('pageerror', (e) => errors.push(e.message));
    const origin = `http://127.0.0.1:${server.httpServer.address().port}/`;
    await firstLab(page, origin);
    assert.match(await page.title(), /BoardEcho/);
    assert.deepEqual(errors, []);
  } finally {
    await browser.close();
  }
} finally {
  await server.close();
}
