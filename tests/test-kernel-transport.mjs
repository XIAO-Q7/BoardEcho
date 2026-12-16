import assert from 'node:assert/strict';
import net from 'node:net';
import { rspClient } from './rsp-client.mjs';
import { readFile } from 'node:fs/promises';
import { createHash } from 'node:crypto';
import { once } from 'node:events';
import { WasiKernelNode } from '@boardecho/protocol/node';
const manifest = JSON.parse(await readFile('vendor/kernel/kernel-manifest.json', 'utf8'));
for (const [f, info] of Object.entries(manifest.files))
  assert.equal(
    createHash('sha256')
      .update(await readFile('vendor/kernel/' + f))
      .digest('hex'),
    info.sha256,
  );
const kernel = await WasiKernelNode.create();
let client;
try {
  const file = await kernel.writeFirmware(
    'demo.elf',
    await readFile('packages/web-app/public/samples/f429-button-led-uart.elf'),
  );
  kernel.call('load', {
    target: 'stm32f429zi',
    firmware_path: file,
    board: { parts: [{ id: 'lcd', type: 'st7789', params: { width: 32, height: 24 } }] },
  });
  const frame = kernel.frame('lcd');
  assert.equal(frame.width, 32);
  assert.equal(frame.height, 24);
  assert.equal(frame.rgb.byteLength, 32 * 24 * 3);
  assert.equal(kernel.frame('lcd'), null);
  const bridge = await kernel.startGdbTcpServer(0);
  client = net.connect(bridge.port, '127.0.0.1');
  await once(client, 'connect');
  const { take, packet, reply } = rspClient(client);
  client.write('$?#00');
  assert.equal((await take(1)).toString(), '-');
  const q = packet('?');
  client.write(q.subarray(0, 2));
  client.write(q.subarray(2));
  assert.equal((await take(1)).toString(), '+');
  const stop = await reply();
  client.write('-');
  assert.equal(await reply(), stop);
  client.write('+');
  client.write(packet('QStartNoAckMode'));
  assert.equal((await take(1)).toString(), '+');
  assert.equal(await reply(), 'OK');
  client.write('+');
  // Escaped binary X writes and RAM peeks must agree, byte for byte.
  client.write(packet(Buffer.concat([Buffer.from('X20000004,4:'), Buffer.from([35, 36, 42, 125])])));
  assert.equal(await reply(), 'OK');
  assert.equal(kernel.call('inspect', { kind: 'ram', addr: '0x20000004', len: 4 }).hex, '23242a7d');
  const running = new Promise(
    (ok) =>
      (bridge.onStateTick = () => {
        if (bridge.running) ok();
      }),
  );
  client.write(packet('vCont;c'));
  await Promise.race([
    running,
    new Promise((_, fail) => setTimeout(() => fail(Error('No GDB state tick')), 3000).unref()),
  ]);
  client.write(Buffer.from([3]));
  assert.match(await reply(), /^T02/);
  assert.equal(bridge.running, false);
  console.log(
    'PASS: kernel manifest, WASI firmware file, RGB888 frame, fragmented RSP, checksum/retransmit, no-ack, binary escaping and Ctrl-C.',
  );
} finally {
  client?.destroy();
  await kernel.dispose();
}
