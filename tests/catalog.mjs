import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
const read = (file) => readFileSync(file, 'utf8');
const version = JSON.parse(read('package.json')).version;
for (const lang of ['zh', 'en']) {
  const html = read(`dist/site/${lang}/matrix.html`);
  const community = read(`dist/site/${lang}/community.html`);
  for (const key of [
    'STM32F429ZI',
    'STM32U585CI',
    'ESP32-S3',
    'F407VG',
    'LCD1602',
    'BME280',
    'Zephyr',
    'MicroPython',
    'RT-Thread',
    '0x379E9F06',
    'FMC',
    '0xA0000140',
    'ArduinoMorseEncoder',
    version,
  ])
    assert.ok(html.includes(key), key);
  for (const key of [
    '1139768563',
    'github.com/XIAO-Q7/BoardEcho',
    '/releases',
    '/issues/new/choose',
    version,
  ])
    assert.ok(community.includes(key), key);
  assert.ok(!/\/home\/|\/tmp\/|private\/|file:\/\//.test(html));
  assert.equal((html.match(/data-sample=/g) || []).length, 13);
  assert.ok((html.match(/<table/g) || []).length >= 4);
  assert.ok(read(`dist/site/${lang}/index.html`).includes('matrix.html'));
}
console.log('Catalog and community: English and Chinese passed');
