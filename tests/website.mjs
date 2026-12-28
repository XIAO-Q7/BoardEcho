import assert from 'node:assert/strict';
import { existsSync, readFileSync, readdirSync } from 'node:fs';
import { resolve, sep } from 'node:path';
import { createServer } from 'node:http';
import { launchBrowser } from './browser.mjs';

const root = resolve('dist/site');
const version = JSON.parse(readFileSync('package.json', 'utf8')).version;
const repo = 'https://github.com/XIAO-Q7/BoardEcho';
const release = `${repo}/releases/tag/v${version}`;
const downloads = `${repo}/releases/download/v${version}/`;
const releaseLinks = new Set([
  release,
  `${repo}/issues/new/choose`,
  `${downloads}SHA256SUMS`,
  ...['Windows-x64.zip', 'Linux-x64.tar.gz', 'Linux-arm64.tar.gz', 'macOS-arm64.tar.gz', 'Web.zip',
    'VSCode.vsix', 'Examples.zip', 'Part-SDK.zip', 'Tool-SDK.zip'].map(name => `${downloads}BoardEcho-v${version}-${name}`),
]);
for (const lang of ['zh', 'en']) {
  const home = readFileSync(resolve(root, lang, 'index.html'), 'utf8');
  const community = readFileSync(resolve(root, lang, 'community.html'), 'utf8');
  const install = readFileSync(resolve(root, lang, 'install.html'), 'utf8');
  assert.ok(home.includes('href="community.html#downloads"'), `Missing ${lang} home download link`);
  assert.ok(home.includes(`href="${repo}"`), `Missing ${lang} source link`);
  assert.ok(install.includes('href="community.html#downloads"'));
  for (const link of releaseLinks) assert.ok(community.includes(`href="${link}"`), `Missing ${lang} ${link}`);
  assert.doesNotMatch(home + community + install, /暂未公开发布|尚未公开发布|在线预览版|仓库目前为私有|currently private|not yet public|in browser preview|Preview & feedback/i);
}
assert.ok(existsSync(root + '/zh/index.html'), 'Missing Chinese website');
const prefix = '/BoardEcho/';
const files = new Set(
  readdirSync(root, { recursive: true, withFileTypes: true })
    .filter((entry) => entry.isFile())
    .map((entry) => resolve(entry.parentPath, entry.name).slice(root.length + 1).split(sep).join('/')),
);
for (const name of ['LICENSE', 'LICENSE-DOCS.txt', 'LICENSING.md', 'NOTICE']) {
  assert.deepEqual(readFileSync(resolve(root, 'kit', name)), readFileSync(name), name);
}
assert.deepEqual(
  readFileSync(resolve(root, 'lab/notices/Monaco-ThirdPartyNotices.txt')),
  readFileSync('node_modules/monaco-editor/ThirdPartyNotices.txt'),
);
const errors = [];
const engineNotice = readFileSync('NOTICE', 'utf8');
for (const credit of ['STM32_open_pin_data', 'STM32F429.svd', 'STM32U585.svd', 'esp32s3.svd', 'Max Filippov']) {
  assert.ok(engineNotice.includes(credit), `Missing hardware attribution: ${credit}`);
}
for (const path of ['lab/notices/NOTICE', 'lab/kernel/notices/BoardEcho-NOTICE']) {
  assert.equal(readFileSync(resolve(root, path), 'utf8'), engineNotice, `Stale attribution: ${path}`);
}
// A notice is useful only if visitors can reach it from the licence section.
const notices = [
  'kit/NOTICE',
  'worker-notices.md',
  ...[...files].filter(
    (name) =>
      /^lab\/(?:kernel\/)?notices\/[^/]+$/.test(name) &&
      !['LICENSE', 'LICENSING.md', 'LICENSE-DOCS.txt', 'NOTICE'].includes(name.split('/').at(-1)),
  ),
];
for (const lang of ['zh', 'en']) {
  const support = readFileSync(resolve(root, lang, 'support.html'), 'utf8');
  const section = support.split('id="third-party"')[1]?.split('<nav class="turn">')[0];
  assert.ok(section, `Missing ${lang} third-party index`);
  const linked = [...section.matchAll(/href="([^"]+)"/g)]
    .map((m) => m[1])
    .filter((href) => !href.startsWith('#'));
  assert.deepEqual(new Set(linked), new Set(notices.map((path) => `../${path}`)), `${lang} notice links`);
}
const server = createServer((req, res) => {
  const path = decodeURIComponent(new URL(req.url, 'http://localhost').pathname);
  const relative = path.slice(prefix.length) + (path.endsWith('/') ? 'index.html' : '');
  if (!path.startsWith(prefix) || !files.has(relative) || relative.includes('..')) {
    res.writeHead(404);
    res.end();
    return;
  }
  const types = {
    html: 'text/html; charset=utf-8',
    js: 'text/javascript',
    mjs: 'text/javascript',
    css: 'text/css',
    wasm: 'application/wasm',
    svg: 'image/svg+xml',
    png: 'image/png',
    json: 'application/json',
  };
  res.setHeader('Content-Type', types[relative.split('.').pop()] ?? 'application/octet-stream');
  res.end(readFileSync(resolve(root, relative)));
});
let browser;
try {
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  const base = `http://127.0.0.1:${server.address().port}${prefix}`;
  for (const path of notices) {
    const response = await fetch(base + path, { redirect: 'error' });
    assert.equal(response.status, 200, path);
    const body = readFileSync(resolve(root, path));
    assert.ok(body.toString('utf8').trim(), `Empty notice: ${path}`);
    assert.deepEqual(Buffer.from(await response.arrayBuffer()), body, path);
  }
  for (const lang of ['zh', 'en']) {
    assert.ok(files.has(`${lang}/about.html`), 'Missing product introduction: ' + lang);
  }
  browser = await launchBrowser();
  const ctx = await browser.newContext({ locale: 'zh-CN', hasTouch: true });
  const page = await ctx.newPage();
  page.setDefaultTimeout(8000);
  page.on('pageerror', (e) => errors.push(e.message));
  page.on('console', (m) => {
    if (m.type() === 'error') errors.push(m.text());
  });
  ctx.on('request', (r) => {
    if (/^https?:/.test(r.url()) && !r.url().startsWith(base)) errors.push('offsite ' + r.url());
  });
  ctx.on('response', (r) => {
    if (r.status() >= 400) errors.push(r.url());
  });
  const $ = (s) => page.locator(s);
  const ready = () => $('#bench[data-state="ready"]').waitFor();
  const lit = async (led, pc, pb) => {
    await $(`#bench[data-lit="${led}"]`).waitFor();
    assert.equal(await $('#pc').textContent(), pc);
    assert.equal(await $('#pb').textContent(), pb);
  };
  await page.goto(base);
  await ready();
  assert.ok(page.url().includes('/zh/'));
  for (const colorScheme of ['dark', 'light']) {
    await page.emulateMedia({ colorScheme });
    const background = await $('html').evaluate((e) => getComputedStyle(e).backgroundColor);
    assert.equal(Number(background.match(/\d+/g)[1]) > 150, colorScheme === 'light');
    await ready();
  }
  for (const lang of ['zh', 'en']) {
    if (lang === 'en') {
      await $('#language').click();
      await ready();
    }
    assert.equal((await $('html').getAttribute('lang')).slice(0, 2), lang);
    assert.equal(await $('#uart').textContent(), 'F');
    await page.keyboard.down('b');
    await lit(true, '1', '1');
    await page.keyboard.up('b');
    await lit(false, '0', '0');
    await $('#noop').click();
    await ready();
    assert.equal(await $('#pb').textContent(), 'Z');
    await page.keyboard.down('b');
    await $('#bench[data-down="true"]').waitFor();
    await lit(false, '1', 'Z');
    await page.keyboard.up('b');
    await $('#bench[data-down="false"]').waitFor();
    await lit(false, '0', 'Z');
    await $('#drive').click();
    await ready();
    const rect = await $('#b1').boundingBox();
    await page.mouse.move(rect.x + rect.width / 2, rect.y + rect.height / 2);
    await page.mouse.down();
    await lit(true, '1', '1');
    await page.mouse.move(5, 5);
    await page.mouse.up();
    await lit(false, '0', '0');
    console.log(lang, 'F429: PC13 / PB0 high then low; control Z, mouse release OK');
  }
  await page.goto(base);
  await ready();
  assert.ok(page.url().includes('/en/'));
  await $('#open-lab').click();
  await page.getByTestId('loaded-image').filter({ hasText: 'f429-button-led-uart.elf' }).waitFor();
  await page.getByRole('button', { name: 'Run + capture', exact: true }).click();
  await page.locator('.state-pill').filter({ hasText: 'Running' }).waitFor();
  await page.keyboard.down('b');
  await $('[data-part="ld1"][data-on="1"]').waitFor();
  await page.keyboard.up('b');
  await $('[data-part="ld1"][data-on="0"]').waitFor();
  console.log('Full workbench passed under ' + prefix);
  await page.goto(base + 'en/tools.html');
  const snippet = await $('article pre code').first().textContent();
  await page.goto(base + 'lab/');
  await $('.state-pill').filter({ hasText: 'Ready' }).waitFor();
  const button = (name) => page.getByRole('button', { name, exact: true });
  await button('Plugins').click();
  await page
    .getByLabel('Load local plugin')
    .setInputFiles({ name: 'counter.mjs', mimeType: 'text/javascript', buffer: Buffer.from(snippet) });
  await $('[data-plugin="lab.counter"]').waitFor();
  await button('Close plugins').click();
  await page.getByText('Counter', { exact: true }).first().click();
  await page.getByText(/^Executed: 0$/).waitFor();
  await button('Step').click();
  await page.getByText(/^Executed: [1-9]/).waitFor();
  console.log('Tool SDK manual panel installed and advanced');
  await page.goto(base + 'zh/samples.html');
  const examples = await $('article a[href*="?demo="]').evaluateAll((links) => links.map((a) => a.href));
  const images = [...files].filter((f) => /^lab\/samples\/.+\.elf$/.test(f));
  assert.deepEqual(
    examples.map((url) => 'lab/samples/' + new URL(url).searchParams.get('demo') + '.elf').sort(),
    images.sort(),
  );
  for (const href of examples) {
    await page.goto(href);
    await page
      .getByTestId('loaded-image')
      .filter({ hasText: new URL(href).searchParams.get('demo') + '.elf' })
      .waitFor();
    await $('.state-pill').filter({ hasText: '就绪' }).waitFor();
  }
  console.log(examples.length, 'example images ready');
  await page.setViewportSize({ width: 390, height: 840 });
  await page.goto(base + 'zh/');
  await ready();
  const bbox = await $('#b1').boundingBox();
  const touch = await ctx.newCDPSession(page);
  await touch.send('Input.dispatchTouchEvent', {
    type: 'touchStart',
    touchPoints: [{ x: bbox.x + bbox.width / 2, y: bbox.y + bbox.height / 2 }],
  });
  await lit(true, '1', '1');
  await touch.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
  await lit(false, '0', '0');
  await touch.detach();
  await $('#noop').click();
  await ready();
  await $('#language').click();
  await ready();
  await lit(false, '0', 'Z');
  await page.goto(base + 'zh/start.html');
  await $('#chapters summary').click();
  await $('#chapters a[href="signals.html"]').click();
  await page.waitForURL(/signals.html$/);
  await $('#search').fill('PC13');
  await $('#results a').first().waitFor();
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('Escape');
  await page.waitForTimeout(50);
  assert.ok(await $('#results').isHidden());
  for (const lang of ['en', 'zh']) {
    await page.setViewportSize({ width: 320, height: 820 });
    await page.goto(base + lang + '/');
    await ready();
    assert.ok(await $('header a[href="about.html"]').isVisible());
    await $('main a[href="about.html"]').click();
    await page.waitForURL(base + lang + '/about.html');
    assert.match(await $('h1').innerText(), lang === 'zh' ? /关于 BoardEcho/ : /About BoardEcho/);
    const demos = ['u585-st7789-spi-dma', 'f429-diagnostics-lab', 'f429-imu-tilt-display'];
    const links = $('#scenarios a[href*="?demo="]');
    assert.deepEqual(
      await links.evaluateAll((items) => items.map((a) => a.href)),
      demos.map((id) => base + 'lab/?demo=' + id),
    );
    assert.doesNotMatch(await $('.about').innerText(), /旋钮|编码器|encoder|R\+-|R-\+/i);
    const scenarios = $('#scenarios li');
    assert.equal(await scenarios.count(), demos.length);
    for (const [i, markers] of [
      ['DMA', 'SPI', 'ST7789', 'KEY'],
      ['X', 'NaN', 'FPSCR', 'PC', 'CFSR', 'JSON'],
      ['3D', 'I²C', 'ST7789'],
    ].entries()) {
      const content = await scenarios.nth(i).innerText();
      for (const marker of markers)
        assert.ok(content.includes(marker), `Missing ${marker} in ${lang} scenario`);
    }
    assert.equal(await $('#scenarios a[href="debug.html#fault"]').count(), 1);
    assert.deepEqual(
      await $('#scenarios img').evaluateAll((images) =>
        images.map((img) => [img.naturalWidth, img.naturalHeight]),
      ),
      [
        [96, 64],
        [96, 64],
        [64, 48],
        [64, 48],
      ],
    );
    for (const scheme of ['light', 'dark']) {
      await page.emulateMedia({ colorScheme: scheme });
      for (const width of [320, 390, 768, 820, 1024, 1440]) {
        await page.setViewportSize({ width, height: 820 });
        assert.equal(
          await page.evaluate(() => document.documentElement.scrollWidth),
          width,
          `${lang} ${scheme}`,
        );
        assert.ok(
          await links.evaluateAll((items) =>
            items.every((a) => {
              const box = a.getBoundingClientRect();
              return box.height >= 44 && box.left >= 0 && box.right <= innerWidth;
            }),
          ),
        );
      }
    }
    for (const [i, id] of demos.entries()) {
      await links.nth(i).click();
      await page.waitForURL(base + 'lab/?demo=' + id);
      await page
        .getByTestId('loaded-image')
        .filter({ hasText: id + '.elf' })
        .waitFor();
      await $('.state-pill')
        .filter({ hasText: /就绪|Ready/ })
        .waitFor();
      await page.goBack();
      await page.waitForURL(base + lang + '/about.html');
    }
    await page.setViewportSize({ width: 320, height: 820 });
    await $('main a[href="#principles"]').click();
    await $('#language').click();
    const other = lang === 'zh' ? 'en' : 'zh';
    await page.waitForURL(base + other + '/about.html#principles');
    const heading = await $('#principles').boundingBox();
    assert.ok(heading.y >= 0 && heading.y < 820, 'Translated section should be in view');
    await $('main a[href="parts.html"]').click();
    await page.waitForURL(base + other + '/parts.html');
    await $('header a[href="about.html"]').click();
    await page.waitForURL(base + other + '/about.html');
    console.log(lang, 'product introduction, section link, SDK and language switch OK');
    assert.ok(files.has(`${lang}/start.html`), 'Missing manual: ' + lang);
    await page.goto(base + lang + '/start.html');
    await $('#search').fill('quadrature');
    await $('#results a[href^="parts.html"]').first().click();
    await page.waitForURL(/parts.html/);
    assert.match(await $('article').innerText(), /quadrature\.part\.wasm/);
    await $('#language').click();
    assert.equal(page.url().split('/').at(-2), lang === 'zh' ? 'en' : 'zh');
    assert.match(page.url(), /parts.html/);
    await page.goto(base + lang + '/matrix.html');
    await $('#catalog-filter').fill('MicroPython');
    assert.equal(await $('.catalog tbody tr:visible').count(), 2);
    await $('#catalog-clear').click();
    assert.equal(await $('[data-sample]:visible').count(), 13);
    await $('header a[href="community.html"]').click();
    assert.equal(await $('.group-id strong').textContent(), '1139768563');
    assert.ok(files.has(`${lang}/modeling.html`), 'Missing part modelling workflow');
    await page.goto(base + lang + '/modeling.html');
    for (const id of ['scope', 'model', 'timing', 'controls', 'hardware', 'cost', 'handoff']) {
      assert.equal(await $(`article h2#${id}`).count(), 1);
    }
    assert.match(await $('article').innerText(), /9\.3 ms/);
    assert.ok(await $('article a[href="../kit/part-sdk/MODEL-CHECKLIST.md"]').count());
    const index = JSON.parse(readFileSync(resolve(root, lang, 'search.json'), 'utf8'));
    assert.ok(index.some((item) => item.href === 'modeling.html#timing'));
    const pages = [...files].filter((f) => f.startsWith(lang + '/') && f.endsWith('.html'));
    assert.ok(pages.length >= 14);
    for (const file of pages) {
      await page.goto(base + file);
      const links = await page.evaluate(() => [...document.querySelectorAll('a[href]')].map((e) => e.href));
      for (const url of links) {
        const u = new URL(url);
        if (url === repo || (file.endsWith('/community.html') && releaseLinks.has(url))) continue;
        assert.ok(url.startsWith(base), url);
        const path = u.pathname.slice(prefix.length) + (u.pathname.endsWith('/') ? 'index.html' : '');
        assert.ok(files.has(path), file + ' → ' + url);
        if (u.hash)
          assert.ok(readFileSync(resolve(root, path), 'utf8').includes(`id="${u.hash.slice(1)}"`), url);
      }
      assert.equal(await $('h1').count(), 1, file);
      assert.equal(await $('header a[href="about.html"]').count(), 1, file);
      if (lang === 'en')
        assert.doesNotMatch((await $('body').innerText()).replace('中文', ''), /[\u4e00-\u9fff]/);
      for (const width of [1440, 820, 390, 320]) {
        await page.setViewportSize({ width, height: 865 });
        assert.equal(
          await page.evaluate(() => document.documentElement.scrollWidth),
          width,
          file + ' overflow',
        );
      }
    }
    console.log(lang, pages.length, 'pages and links checked');
    await page.setViewportSize({ width: 1280, height: 800 });
  }
  assert.deepEqual(errors, []);
} finally {
  await browser?.close();
  server.close();
  server.closeAllConnections();
}
