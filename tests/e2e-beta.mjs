import assert from 'node:assert/strict';
import { readFile, writeFile } from 'node:fs/promises';
const button = (page, name) => page.getByRole('button', { name, exact: true });
const state = (page, text) => page.locator('.state-pill').filter({ hasText: text }).waitFor();
const lamp = (page, on) => page.locator(`[data-part="ld1"][data-on="${+on}"]`).waitFor();
async function download(page, name) {
  const downloaded = page.waitForEvent('download');
  await button(page, name).click();
  return readFile(await (await downloaded).path(), 'utf8');
}
export async function keys(page, origin) {
  await page.goto(origin);
  await state(page, 'Ready');
  const b1 = page.locator('[data-part="b1"]');
  await b1.locator('header').click();
  const picker = page.getByLabel('Keyboard binding');
  assert.equal(await picker.count(), 1, 'a locked reference button can be bound');
  await picker.selectOption('KeyK');
  await button(page, 'Close inspector').click();
  await button(page, 'Validate & Save').click();
  await page.getByTestId('circuit-status').filter({ hasText: 'Saved circuit' }).waitFor();
  await page.reload();
  await state(page, 'Ready');
  await b1.locator('kbd').filter({ hasText: 'K' }).waitFor();
  await button(page, '▶ Run').click();
  await state(page, 'Running');
  await page.keyboard.down('k');
  await lamp(page, true);
  await page.keyboard.down('k');
  await page.keyboard.up('k');
  await lamp(page, false);
  await b1.getByText(/1 presses/).waitFor();
  await page.keyboard.down('k');
  await lamp(page, true);
  const box = await button(page, 'Hold b1').boundingBox();
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
  await page.keyboard.up('k');
  await page.waitForFunction(
    (x) => Number(document.querySelector('[data-testid=executed]').textContent) > x + 40000,
    Number(await page.getByTestId('executed').textContent()),
  );
  assert.equal(await page.locator('[data-part="ld1"]').getAttribute('data-on'), '1');
  await page.mouse.up();
  await lamp(page, false);
  await page.keyboard.down('k');
  await lamp(page, true);
  await page.evaluate(() => window.dispatchEvent(new Event('blur')));
  await lamp(page, false);
  await page.keyboard.up('k');
  await b1.getByText(/3 presses/).waitFor();
  await page.getByLabel('UART RX', { exact: true }).press('k');
  await page.getByLabel('Pin search').press('k');
  await b1.locator('header').click();
  await picker.focus();
  await page.keyboard.press('k');
  await button(page, 'Close inspector').click();
  await button(page, 'Pause').click();
  await state(page, 'Paused');
  await b1.getByText(/3 presses/).waitFor();
  await button(page, 'Auto-layout').click();
  const doc = JSON.parse(await download(page, 'Export circuit'));
  assert.equal(doc.layout.b1.key, 'KeyK');
  assert.equal(JSON.stringify(doc.board).includes('KeyK'), false);
  await b1.locator('header').click();
  await picker.selectOption('');
  await button(page, 'Close inspector').click();
  await button(page, 'Validate & Save').click();
  await page.getByTestId('circuit-status').filter({ hasText: 'Saved circuit' }).waitFor();
  await page.reload();
  await state(page, 'Ready');
  assert.equal(await b1.locator('kbd').count(), 0);
  console.log('PASS: mapping, persistence, repeat, overlapping pointer, focus, blur, layout export & unbind');
}
export async function gamepadKeys(page, origin) {
  await page.goto(origin);
  await state(page, 'Ready');
  await page.getByLabel('Built-in demo').selectOption('f429-snake');
  await page.getByTestId('loaded-image').filter({ hasText: 'f429-snake.elf' }).waitFor();
  await button(page, 'Bind key for up').click();
  const picker = page.getByLabel('Keyboard binding');
  await picker.selectOption('ArrowUp');
  await button(page, 'Close inspector').click();
  await button(page, 'Bind key for left').click();
  assert.equal(await picker.locator('[value="ArrowUp"]').evaluate((o) => o.disabled), true);
  await button(page, 'Close inspector').click();
  await button(page, 'Run at 1×').click();
  await state(page, 'Running');
  await page.keyboard.down('ArrowUp');
  await page
    .locator('[data-part="up"]')
    .getByText(/1 presses/)
    .waitFor();
  await page.keyboard.up('ArrowUp');
  await page.getByTestId('input-receipt').filter({ hasText: 'up released' }).waitFor();
  await page.keyboard.press('ArrowRight');
  await button(page, 'Pause').click();
  await state(page, 'Paused');
  await button(page, 'Record / Replay').click();
  const trace = JSON.parse(await download(page, 'Export transcript'));
  assert.equal(trace.inputs.length, 3, 'two GPIO events, one unbound Gamepad command');
  assert.deepEqual(
    trace.inputs.map((i) => i.event),
    [
      { kind: 'part', action: 'press', part: 'up', value: true },
      { kind: 'part', action: 'press', part: 'up', value: false },
      { kind: 'usart_byte', component: 'usart1', byte: 100, flags: 0 },
    ],
  );
  console.log('PASS: Snake custom ArrowUp controls GPIO only; unbound ArrowRight remains UART');
}

export async function firstLab(page, origin) {
  const originalSize = page.viewportSize();
  await page.setViewportSize({ width: 1366, height: 768 });
  await page.goto(origin);
  await state(page, 'Ready');
  const saved = await page.evaluate(() => localStorage.getItem('twinbench:stm32f429zi'));
  const entry = page.getByRole('link', { name: 'First lab', exact: true });
  assert.equal(await entry.count(), 1, 'First lab is discoverable without a link');
  const link = await entry.evaluate((a) => a.href);
  assert.equal(new URL(link).searchParams.get('demo'), 'f429-button-led-uart');
  for (const positive of [true, false]) {
    const id = positive ? 'f429-button-led-uart' : 'f429-noop';
    await page.goto(positive ? link : new URL('?demo=' + id, link).href);
    await page
      .getByTestId('loaded-image')
      .filter({ hasText: id + '.elf' })
      .waitFor();
    await state(page, 'Ready');
    await page.locator('[data-part="b1"] kbd').filter({ hasText: 'B' }).waitFor();
    const run = button(page, 'Run + capture');
    await run.click();
    await state(page, 'Running');
    await page.locator('[data-panel="logic"]').getByText('Capturing', { exact: true }).waitFor();
    await button(page, 'PC13').waitFor();
    await button(page, 'PB0').waitFor();
    const scope = page.locator('[data-panel="logic"] canvas');
    await page.waitForFunction(
      () => document.querySelector('[data-panel="logic"] canvas')?.style.height === '96px',
    );
    const wave = await scope.boundingBox();
    assert.ok(wave.y + wave.height <= 768, 'both traces fit the laptop viewport');
    await page.waitForFunction(
      () => {
        const c = document.querySelector('.canvas-area').getBoundingClientRect();
        return [...document.querySelectorAll('.canvas-area .module')].every((el) => {
          const b = el.getBoundingClientRect();
          return b.top >= c.top && b.bottom <= c.bottom && b.left >= c.left && b.right <= c.right;
        });
      },
      null,
      { timeout: 2000 },
    );
    await page.keyboard.down('b');
    await page.getByTestId('input-receipt').filter({ hasText: 'b1 pressed' }).waitFor();
    await lamp(page, positive);
    await page.waitForFunction(
      (x) => Number(document.querySelector('[data-testid=executed]').textContent) > x + 120000,
      Number(await page.getByTestId('executed').textContent()),
    );
    await page.keyboard.up('b');
    await page.getByTestId('input-receipt').filter({ hasText: 'b1 released' }).waitFor();
    await lamp(page, false);
    await button(page, 'Pause').click();
    await state(page, 'Paused');
    await button(page, 'Stop capture').click();
    const csv = await download(page, 'Export CSV');
    await writeFile(`test-results/${id}-lab.csv`, csv);
    const events = csv
      .trim()
      .split('\n')
      .slice(1)
      .map((l) => l.split(','));
    assert.ok(!events.some((r) => ['gap', 'uart_rx'].includes(r[3])));
    const pins = events.filter((r) => r[3] === 'pin');
    if (!positive)
      assert.deepEqual(
        pins.filter((r) => r[4] === 'gpiob.0').map((r) => r[5]),
        ['floating'],
      );
    const pulse = pins.slice(pins.findIndex((r) => r[4] === 'gpioc.13' && r[5] === 'high'));
    assert.deepEqual(
      pulse.map((r) => r.slice(4, 6)),
      positive
        ? [
            ['gpioc.13', 'high'],
            ['gpiob.0', 'high'],
            ['gpioc.13', 'low'],
            ['gpiob.0', 'low'],
          ]
        : [
            ['gpioc.13', 'high'],
            ['gpioc.13', 'low'],
          ],
    );
    assert.ok(pulse.every((r, i) => !i || +r[1] > +pulse[i - 1][1]));
    await page.screenshot({ path: `test-results/${id}-lab.png`, fullPage: true });
    await button(page, 'All controls').click();
    await button(page, 'Record / Replay').click();
    const transcript = await download(page, 'Export transcript');
    await writeFile(`test-results/${id}-lab.json`, transcript);
    const bundle = JSON.parse(transcript);
    assert.deepEqual(
      bundle.inputs.map((i) => i.event),
      [true, false].map((value) => ({ kind: 'part', part: 'b1', action: 'press', value })),
    );
    await button(page, 'Replay inputs').click();
    await state(page, 'Running');
    await page.waitForFunction(
      (pos) => Number(document.querySelector('[data-testid=executed]').textContent) > pos + 1024,
      bundle.inputs[1].position,
    );
    await page
      .locator('[data-part="b1"]')
      .getByText(/1 presses/)
      .waitFor();
    await page
      .locator('[data-part="ld1"]')
      .getByText(positive ? /2 toggles/ : /0 toggles/)
      .waitFor();
    assert.equal(
      await page.locator('[data-part="b1"] kbd').textContent({ timeout: 1500 }),
      'B',
      'replay must keep the button mapping for the same board',
    );
    console.log(id, pulse.map((r) => r[4] + '=' + r[5] + '@' + r[1]).join(' '));
  }
  assert.equal(await page.evaluate(() => localStorage.getItem('twinbench:stm32f429zi')), saved);
  await page.setViewportSize(originalSize);
  console.log('PASS: first lab, both firmwares, digital edges + browser replay');
}
export async function links(page, origin) {
  await page.goto(origin);
  await state(page, 'Ready');
  const saved = await page.evaluate(() => localStorage.getItem('twinbench:stm32f429zi'));
  for (const [id, target] of [
    ['u585-st7789-spi-dma', 'stm32u585ci'],
    ['esp32s3-ram-heartbeat', 'esp32s3'],
    ['f429-snake', 'stm32f429zi'],
  ]) {
    await page.goto(new URL('?demo=' + id, origin).href);
    await page
      .getByTestId('loaded-image')
      .filter({ hasText: id + '.elf' })
      .waitFor();
    assert.equal(await page.getByLabel('Target board').inputValue(), target);
    assert.equal(await page.getByLabel('Built-in demo').inputValue(), id);
    await state(page, 'Ready');
  }
  await page.locator('[data-panel="Gamepad"]').waitFor();
  await button(page, 'Bind key for play').click();
  await page.getByLabel('Keyboard binding').selectOption('Digit7');
  await button(page, 'Close inspector').click();
  await button(page, 'Validate & Save').click();
  await page.getByTestId('circuit-status').filter({ hasText: 'Saved circuit' }).waitFor();
  await page.reload();
  await state(page, 'Ready');
  await page.locator('[data-part="play"] kbd').filter({ hasText: '7' }).waitFor();
  assert.equal(await page.evaluate(() => localStorage.getItem('twinbench:stm32f429zi')), saved);
  await page.goto(new URL('?demo=not-an-example', origin).href);
  await state(page, 'Ready');
  await page.getByTestId('loaded-image').filter({ hasText: 'f429-button-led-uart.elf' }).waitFor();
  assert.equal(await button(page, 'Run + capture').count(), 0);
  await page.evaluate(() =>
    localStorage.setItem('twinbench.disabled-tools.v1', JSON.stringify(['twinbench.logic'])),
  );
  await page.goto(new URL('?demo=f429-button-led-uart', origin).href);
  await state(page, 'Ready');
  await page.getByText(/Enable Logic Analyzer in Plugins/).waitFor();
  assert.equal(await button(page, 'Run + capture').count(), 0);
  await button(page, '▶ Run').click();
  await state(page, 'Running');
  await page.keyboard.down('b');
  await lamp(page, true);
  await button(page, 'Pause').click();
  await state(page, 'Paused');
  await page.getByTestId('input-receipt').filter({ hasText: 'b1 released' }).waitFor();
  await page.keyboard.up('b');
  await button(page, '▶ Continue').click();
  await lamp(page, false);
  await button(page, 'All controls').click();
  await page.keyboard.down('b');
  await lamp(page, true);
  await page.getByLabel('Target board').selectOption('stm32u585ci');
  await page.getByTestId('loaded-image').filter({ hasText: 'u585-button-led-uart.elf' }).waitFor();
  await page.keyboard.up('b');
  await button(page, 'Record / Replay').click();
  assert.deepEqual(JSON.parse(await download(page, 'Export transcript')).inputs, []);
  await page.evaluate(() => localStorage.removeItem('twinbench.disabled-tools.v1'));
  console.log(
    'PASS: links across three boards, saved demo isolation, invalid id, disabled tool, pause and board cleanup',
  );
}
