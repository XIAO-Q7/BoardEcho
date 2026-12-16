import type { FlashMap, WorkbenchHost } from '@boardecho/protocol';

// Use existing bounded reads. Never return a partial BIN or combine captures from different stops.
export async function readFlashRange(
  host: WorkbenchHost,
  map: FlashMap,
  region: { offset: number; size: number },
  origin: { generation: number; position: number },
  current: () => boolean,
  progress: (bytes: number) => void,
) {
  const { offset, size } = region;
  if (
    !Number.isSafeInteger(offset) ||
    !Number.isSafeInteger(size) ||
    offset < 0 ||
    size < 1 ||
    size > 16 * 1024 * 1024 ||
    offset + size > map.capacity
  )
    throw Error('Invalid Flash region.');
  const bytes = new Uint8Array(size);
  for (let at = 0; at < size;) {
    if (!current()) throw Error('Board changed. Export cancelled.');
    const len = Math.min(size - at, 65536);
    const { hex } = await host.inspect({
      kind: 'memory',
      space: map.model === 'nor' ? 'nor' : 'cpu',
      core_id: 0,
      addr: map.base + offset + at,
      len,
      generation: origin.generation,
      position: origin.position,
    });
    if (!current()) throw Error('Board changed. Export cancelled.');
    if (hex.length !== len * 2 || !/^[0-9a-f]+$/i.test(hex))
      throw Error('Incomplete Flash read. Export cancelled.');
    for (let i = 0; i < len; i++) bytes[at + i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16);
    at += len;
    progress(at);
  }
  return bytes;
}
