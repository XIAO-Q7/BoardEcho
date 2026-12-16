<script lang="ts">
  import { translate as tr } from './locale';
  import { onDestroy, untrack } from 'svelte';
  import {
    isEsp32S3Board,
    type PluginContext,
    type MemorySpace,
    type MemorySelection,
  } from '@boardecho/protocol';
  import { hex, downloadBlob } from './circuit';
  let { ctx }: { ctx: PluginContext } = $props();
  const host = $derived(ctx.host);
  const meta = $derived(ctx.view().meta);
  const point = $derived(ctx.view().snapshot!);
  const blocked = $derived(ctx.view().controlled);
  type Region = { label: string; space: MemorySpace; start: number; size?: number };
  type Capture = {
    address: number;
    bytes: Uint8Array;
    position: number;
    previous?: Uint8Array;
    changed: number;
  };
  // The parent keys this component on the loaded board generation. Never infer media from draft settings.
  const s3 = $derived(isEsp32S3Board(meta));
  const regions = $derived.by(() => {
    const r: Region[] = [{ label: 'CPU address', space: 'cpu', start: meta.ram_base }];
    const load = host.lastLoad;
    if (s3) {
      r.push(
        { label: 'SRAM · data', space: 'cpu', start: 0x3fc88000, size: 0x3fd00000 - 0x3fc88000 },
        { label: 'SRAM · instruction', space: 'cpu', start: 0x40370000, size: 0x70000 },
        { label: 'RTC fast', space: 'cpu', start: 0x600fe000, size: 8192 },
        { label: 'RTC slow', space: 'cpu', start: 0x50000000, size: 8192 },
      );
      if (load && 'boot_mode' in load && load.boot_mode === 'flash_boot') {
        r.push(
          { label: 'Boot ROM', space: 'cpu', start: 0x40000000, size: 0x60000 },
          { label: 'Mapped data', space: 'cpu', start: 0x3c000000, size: 0x2000000 },
          { label: 'Mapped instructions', space: 'cpu', start: 0x42000000, size: 0x2000000 },
        );
        if (load.nor_capacity)
          r.push({ label: 'SPI Flash · physical', space: 'nor', start: 0, size: load.nor_capacity });
        if (load.psram_capacity)
          r.push({ label: 'PSRAM · physical', space: 'psram', start: 0, size: load.psram_capacity });
      }
    } else {
      r.push(
        { label: 'Flash', space: 'cpu', start: meta.flash_base, size: meta.flash_size },
        { label: 'SRAM', space: 'cpu', start: meta.ram_base, size: meta.ram_size },
      );
    }
    r.push({ label: 'Peripheral registers', space: 'registers', start: s3 ? 0x6000403c : 0x40000000 });
    return r;
  });
  let selected = $state(0),
    core = $state(0),
    address = $state(untrack(() => hex(meta.ram_base))),
    count = $state(32);
  const region = $derived(regions[selected]);
  const physical = $derived(region.space === 'nor' || region.space === 'psram');
  const registers = $derived(region.space === 'registers');
  const max = $derived(registers ? 256 : 65536);
  const paused = $derived(!blocked && ['Paused', 'Ready', 'Finished', 'Failed'].includes(point.state));
  const flashIndex = $derived(
    regions.findIndex((r) =>
      s3 ? r.space === 'nor' : r.start === meta.flash_base && r.size === meta.flash_size,
    ),
  );
  untrack(() =>
    ctx.command('memory.open', (request) => {
      const { addr, size, space, generation, position } = request as MemorySelection;
      if (
        !paused ||
        flashIndex < 0 ||
        generation !== point.generation ||
        position !== point.position ||
        space !== regions[flashIndex].space ||
        !Number.isSafeInteger(addr) ||
        !Number.isSafeInteger(size) ||
        size < 1
      )
        throw Error('Invalid Flash selection or session changed.');
      choose(flashIndex);
      address = hex(addr);
      count = Math.min(pageBytes, size);
      return read();
    }),
  );
  let capture = $state.raw<Capture>(),
    busy = $state(false),
    error = $state(''),
    page = $state(0);
  const pageBytes = 256;
  let ticket = 0;
  onDestroy(() => {
    ticket++;
  });
  function clear() {
    ticket++;
    busy = false;
    error = '';
    capture = undefined;
    page = 0;
  }
  function choose(index: number) {
    clear();
    selected = index;
    address = hex(region.start);
    count = registers ? 4 : 32;
  }
  async function read() {
    if (!paused || busy) return;
    const id = ++ticket,
      start = address.trim(),
      addr = Number(start),
      len = count;
    const { generation, position } = point;
    const active = host.lastLoad;
    busy = true;
    error = '';
    try {
      if (!/^(?:0x[0-9a-f]+|[0-9]+)$/i.test(start) || !Number.isSafeInteger(addr) || addr > 0xffffffff)
        throw Error('Enter a decimal or 0x hexadecimal address.');
      if (!Number.isInteger(len) || len < 1 || len > max) throw Error(`Enter 1–${max} bytes.`);
      if (registers && (addr % 4 || len % 4))
        throw Error('Register addresses and byte counts must be multiples of 4.');
      if (
        addr + len > 0x100000000 ||
        (region.size && (addr < region.start || addr + len > region.start + region.size))
      )
        throw Error('Requested range exceeds the selected region.');
      const { hex: raw } = await host.inspect({
        kind: 'memory',
        space: region.space,
        addr,
        len,
        core_id: physical ? 0 : core,
        generation,
        position,
      });
      if (ticket !== id) return;
      if (
        !paused ||
        active !== host.lastLoad ||
        point.generation !== generation ||
        point.position !== position
      )
        throw Error('Board changed. Read again.');
      if (raw.length !== 2 * len || !/^[0-9a-f]+$/i.test(raw)) throw Error('Incomplete memory capture.');
      const bytes = Uint8Array.from({ length: len }, (_, i) => parseInt(raw.slice(2 * i, 2 * i + 2), 16));
      const previous = capture?.address === addr && capture.bytes.length === len ? capture.bytes : undefined;
      const changed = previous ? bytes.reduce((n, b, i) => n + Number(previous[i] !== b), 0) : 0;
      capture = { address: addr, bytes, position, previous, changed };
      page = 0;
    } catch (e) {
      if (id === ticket) {
        capture = undefined;
        error = (e as Error).message;
      }
    } finally {
      if (id === ticket) busy = false;
    }
  }
  function save(c: Capture) {
    const name = `${meta.id}-${region.space}${physical ? '' : `-core${core}`}-${hex(c.address)}-p${c.position}.bin`;
    downloadBlob(name, new Blob([new Uint8Array(c.bytes)], { type: 'application/octet-stream' }));
  }
  const rows = $derived.by(() => {
    const c = capture;
    if (!c) return [];
    const first = page * pageBytes,
      limit = Math.min(first + pageBytes, c.bytes.length);
    const lines = [];
    for (let i = first; i < limit; i += 16) {
      const cells = Array.from(c.bytes.subarray(i, i + 16), (b, j) => {
        const old = c.previous?.[i + j];
        return {
          value: b.toString(16).padStart(2, '0'),
          ascii: b >= 32 && b < 127 ? String.fromCharCode(b) : '.',
          old: old !== undefined && old !== b ? old.toString(16).padStart(2, '0') : '',
        };
      });
      lines.push({ addr: hex(c.address + i), cells });
    }
    return lines;
  });
</script>

<section class="memory" aria-label="{$tr('Memory viewer')}">
  <form
    novalidate
    onsubmit={(e) => {
      e.preventDefault();
      void read();
    }}
  >
    <strong>{$tr('Memory')}</strong>

    <select
      aria-label="{$tr('Memory region')}"
      value={selected}
      onchange={(e) => choose(e.currentTarget.selectedIndex)}
    >
      {#each regions as item, i}<option value={i}>{$tr(item.label)}</option>{/each}
    </select>
    {#if s3 && !physical}<select aria-label="{$tr('Memory core')}" bind:value={core} onchange={clear}>
        <option value={0}>{$tr('Core 0')}</option><option value={1}>{$tr('Core 1')}</option>
      </select>{/if}
    <label>
      {physical ? $tr('Offset') : $tr('Address')}<input
        class="address"
        aria-label="{$tr('Memory address')}"
        bind:value={address}
        oninput={clear}
      />
    </label>
    <label>
      {$tr('Bytes')}<input
        class="length"
        aria-label="{$tr('Byte count')}"
        type="number"
        min="1"
        {max}
        bind:value={count}
        oninput={clear}
      />
    </label>
    <button disabled={!paused || busy}>{busy ? $tr('Reading…') : $tr('Read')}</button>
    <button type="button" disabled={!capture || busy} onclick={() => capture && save(capture)}>
      {$tr('Export BIN')}
    </button>
    {#if capture && capture.bytes.length > pageBytes}
      <button type="button" aria-label="{$tr('Previous memory page')}" disabled={!page} onclick={() => page--}>
        ‹
      </button>
      <span>{page + 1} / {Math.ceil(capture.bytes.length / pageBytes)}</span>
      <button
        type="button"
        aria-label="{$tr('Next memory page')}"
        disabled={(page + 1) * pageBytes >= capture.bytes.length}
        onclick={() => page++}
      >
        ›
      </button>
    {/if}
  </form>
  <div class="note" aria-live="polite">
    {#if !paused}<span>{blocked ? $tr('Controls unavailable.') : $tr('Pause to read.')}</span>{/if}
    {#if region.size}<code>{hex(region.start)} – {hex(region.start + region.size - 1)}</code> ·
    {/if}
    {#if physical}{region.space === 'nor'
        ? $tr('Committed bytes only')
        : $tr('Backing bytes, not dirty cache lines')}{:else if registers}{$tr('Aligned 32-bit peek · max 256 B')}{:else}{$tr('CPU view · max 64 KiB')}{/if}
    {#if capture}
      {$tr('· Captured at')} {capture.position}{#if capture.previous}
        · <b>{capture.changed} {$tr('changed')}</b>{/if}{/if}
  </div>
  {#if error}<div class="read-error" role="alert">{error}</div>{/if}
  {#if capture}
    {#key rows}<pre data-testid="memory-bytes">{#each rows as row}<span class="row"
            ><span class="addr">{row.addr}</span>{'  '}{#each row.cells as cell, i}{#if i}{' '}{/if}<span
                class:changed={!!cell.old}
                title={cell.old ? `Was ${cell.old}` : undefined}>{cell.value}</span
              >{/each}{' '.repeat((16 - row.cells.length) * 3 + 2)}<span class="ascii"
              >{#each row.cells as cell}<span class:changed={!!cell.old}>{cell.ascii}</span>{/each}</span
            ></span
          >{/each}</pre>{/key}
  {/if}
</section>

<style>
  .memory {
    grid-column: 1/-1;
    min-width: 0;
    padding: 4px 0 7px;
    border-bottom: 1px solid var(--line);
    font-size: 12px;
  }
  form {
    flex-wrap: wrap;
  }
  label {
    display: flex;
    align-items: center;
    gap: 5px;
    color: var(--muted);
  }
  input {
    font: 12px var(--mono);
    color: var(--ink);
  }
  .address {
    width: 13ch;
  }
  .length {
    width: 10ch;
  }
  .note {
    margin-top: 4px;
    color: var(--muted);
    font-size: 11px;
  }
  .note span,
  .note b {
    color: #ffd88e;
  }
  .read-error {
    color: #ffb4ac;
  }
  pre {
    font: 12px/1.6 var(--mono);
    overflow: auto;
    max-height: 14vh;
    margin: 5px 0 0;
    padding: 4px 8px;
    background: #0b1319;
    border-radius: 5px;
    white-space: pre;
  }
  .row {
    display: block;
    width: max-content;
  }
  .row:hover {
    background: var(--panel);
  }
  .addr {
    color: var(--accent);
  }
  .ascii {
    color: #9ccde7;
  }
  .changed {
    color: #111a21;
    background: #ffcf77;
    border-radius: 2px;
  }
</style>
