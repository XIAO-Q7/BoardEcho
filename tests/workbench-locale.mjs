import assert from 'node:assert/strict';
import { preview } from 'vite';
import { launchBrowser } from './browser.mjs';
const server = await preview({
  configFile: false,
  build: { outDir: 'packages/web-app/dist' },
  preview: { host: '127.0.0.1', port: 0 },
});
let browser;
try {
  browser = await launchBrowser();
  const page = await browser.newPage({ locale: 'zh-CN' });
  page.setDefaultTimeout(5500);
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  const origin = `http://127.0.0.1:${server.httpServer.address().port}/`;
  const button = (name) => page.getByRole('button', { name, exact: true });
  await page.goto(origin + '?demo=f429-button-led-uart');
  await button('运行并采集').click();
  const state = (text) => page.locator('.state-pill').filter({ hasText: text }).waitFor();
  await state('运行中');
  await page.keyboard.down('b');
  await page.locator('[data-part="ld1"][data-on="1"]').waitFor();
  await page.keyboard.up('b');
  await page.locator('[data-part="ld1"][data-on="0"]').waitFor();
  await button('暂停').click();
  await state('已暂停');
  const read = () => page.getByTestId('executed').textContent();
  const before = await read();
  assert.ok(Number(before) > 0);
  await button('English').click();
  await state('Paused');
  assert.equal(await read(), before);
  await button('中文').click();
  await state('已暂停');
  assert.equal(await read(), before);
  await page.goto(origin);
  await state('就绪');
  await page.getByLabel('目标板', { exact: true }).waitFor();
  await button('配置 ld1').click();
  const green = page.locator('#cfg-color option').filter({ hasText: '绿色' });
  assert.equal(await green.getAttribute('value'), 'green', 'choice values are hardware data, not UI labels');
  await page.locator('#cfg-color').selectOption('blue');
  assert.equal(await page.locator('#cfg-color').inputValue(), 'blue');
  await button('关闭配置').click();
  await button('器件库').first().click();
  await page.getByLabel('搜索器件').waitFor();
  await button('关闭器件库').click();
  await button('插件').click();
  await button('关闭插件').click();
  await button('English').click();
  await page.reload();
  await state('Ready');
  await page.getByLabel('Target board').waitFor();
  assert.deepEqual(errors, []);
  console.log('PASS language switch without resetting, persistence, button and panels');
} finally {
  await browser?.close();
  await server.close();
}
