import assert from 'node:assert/strict';

export function rspClient(client) {
  client.setNoDelay(true);
  let bytes = Buffer.alloc(0),
    wake = () => {};
  client.on('data', (b) => {
    bytes = Buffer.concat([bytes, b]);
    wake();
  });
  async function take(len) {
    while (bytes.length < len) {
      await new Promise((ok, fail) => {
        const timeout = setTimeout(() => fail(Error('RSP reply timed out')), 3000);
        wake = () => {
          clearTimeout(timeout);
          ok();
        };
      });
    }
    const b = bytes.subarray(0, len);
    bytes = bytes.subarray(len);
    return b;
  }
  const sum = (b) =>
    b
      .reduce((n, v) => (n + v) % 256, 0)
      .toString(16)
      .padStart(2, '0');
  const packet = (payload) => {
    const wire = Buffer.from(
      [...Buffer.from(payload)].flatMap((b) => ([35, 36, 42, 125].includes(b) ? [125, b ^ 32] : [b])),
    );
    return Buffer.concat([Buffer.from('$'), wire, Buffer.from('#' + sum(wire))]);
  };
  async function reply() {
    assert.equal((await take(1)).toString(), '$');
    const a = [];
    let b;
    while ((b = (await take(1))[0]) !== 35) a.push(b);
    assert.equal((await take(2)).toString(), sum(a));
    return Buffer.from(a).toString();
  }
  return { take, packet, reply };
}
