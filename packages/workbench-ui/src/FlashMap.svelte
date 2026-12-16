<script lang="ts">
  import { translate as tr } from './locale';
  import { onMount, untrack } from 'svelte';
  import type {
    FlashMap,
    FlashPartition,
    FlashUnit,
    StateSnapshot,
    WorkbenchHost,
  } from '@boardecho/protocol';
  import { downloadBlob, hex } from './circuit';
  import { readFlashRange } from './flash-range';
  import FlashFiles from './FlashFiles.svelte';

  let {
    host,
    point,
    close,
    jump,
  }: {
    host: WorkbenchHost;
    point: StateSnapshot;
    close: () => void;
    jump?: (addr: number, size: number) => void;
  } = $props();
  const origin = untrack(() => ({
    generation: point.generation,
    position: point.position,
    load: host.lastLoad,
  }));
  let dialog: HTMLDialogElement;
  let map = $state.raw<FlashMap>();
  let tableAddress = $state('0x8000');
  let partitions = $state(false),
    filter = $state('all'),
    query = $state(''),
    page = $state(0),
    subpage = $state(0);
  let waiting = $state(false),
    exporting = $state(''),
    error = $state('');
  let alive = true;
  const limit = $derived(map?.model === 'nor' ? 16 : 24);
  const stale = $derived(
    origin.generation !== point.generation ||
      origin.position !== point.position ||
      host.lastLoad !== origin.load,
  );
  const snapshotValid = () => alive && !stale && host.lastLoad === origin.load;
  const units = $derived(map?.units ?? []);
  const matches = $derived(
    units.filter((u, i) => {
      const text = query.trim();
      if (text) {
        if (/^0x[0-9a-f]+$/i.test(text)) {
          const offset = Number(text) - (map?.base ?? 0);
          if (offset < u.offset || offset >= u.offset + u.size) return false;
        } else if (!/^\d+$/.test(text) || Number(text) !== i) return false;
      }
      switch (filter) {
        case 'busy':
          return !!u.activity;
        case 'changed':
          return u.changed;
        case 'protected':
          return u.protected;
        case 'blank':
          return u.blank;
        case 'data':
          return !u.blank;
        default:
          return true;
      }
    }),
  );
  const visible = $derived(matches.slice(page * limit, (page + 1) * limit));
  const status = {
    verified: 'MD5 verified',
    unchecked: 'No MD5 record',
    missing: 'No partition table at this offset',
    invalid: 'Invalid or overlapping entries',
    bad_checksum: 'MD5 mismatch',
  };
  function size(n: number) {
    return n % 1048576 === 0 ? `${n / 1048576} MiB` : n % 1024 === 0 ? `${n / 1024} KiB` : `${n} B`;
  }
  function unitName(u: FlashUnit) {
    return map?.model === 'u5' ? `Bank ${u.bank} Page ${u.number}` : `Sector ${u.number}`;
  }
  function purpose(p: FlashPartition) {
    if (p.kind === 0) {
      if (p.subtype === 0) return 'Factory app';
      if (p.subtype >= 16 && p.subtype <= 31) return `OTA app ${p.subtype - 16}`;
      if (p.subtype === 32) return 'Test app';
      return 'Application';
    }
    if (p.kind === 1) {
      const names: Record<number, string> = {
        0: 'OTA selection',
        1: 'PHY calibration',
        2: 'NVS',
        3: 'Core dump',
        4: 'NVS keys',
        5: 'eFuse emulation',
        6: 'Undefined data',
        0x80: 'ESP HTTPD',
        0x81: 'FAT',
        0x82: 'SPIFFS',
        0x83: 'LittleFS',
      };
      return names[p.subtype] ?? 'Custom data';
    }
    return p.kind === 2 ? 'Bootloader' : p.kind === 3 ? 'Partition table' : 'Custom';
  }
  async function scan() {
    if (waiting || exporting || !snapshotValid()) return;
    error = '';
    waiting = true;
    try {
      const text = tableAddress.trim();
      if (!/^(?:0x[0-9a-f]+|[0-9]+)$/i.test(text) || !Number.isSafeInteger(Number(text)))
        throw Error('Invalid table offset.');
      const result = await host.inspect({
        kind: 'flash_map',
        generation: origin.generation,
        position: origin.position,
        table_offset: Number(text),
      });
      if (!snapshotValid()) return;
      map = result;
      page = 0;
    } catch (e) {
      if (alive) error = (e as Error).message;
    } finally {
      if (alive) waiting = false;
    }
  }
  async function save(layout: FlashMap, item: FlashUnit | FlashPartition, label: string) {
    if (exporting || waiting || !snapshotValid()) return;
    error = '';
    exporting = 'Reading…';
    try {
      const bytes = await readFlashRange(host, layout, item, origin, snapshotValid, (n) => {
        exporting = `Exporting ${Math.floor((n / item.size) * 100)}%`;
      });
      if (!snapshotValid()) return;
      const safe = label.replace(/[^a-zA-Z0-9_-]/g, '_');
      downloadBlob(
        `flash-${safe}-${hex(layout.base + item.offset)}-p${origin.position}.bin`,
        new Blob([bytes], { type: 'application/octet-stream' }),
      );
    } catch (e) {
      if (alive) error = (e as Error).message;
    } finally {
      if (alive) exporting = '';
    }
  }
  onMount(() => {
    dialog.showModal();
    void scan();
    return () => {
      alive = false;
      dialog.close();
    };
  });
</script>

<dialog
  bind:this={dialog}
  aria-labelledby="flash-title"
  oncancel={(e) => {
    e.preventDefault();
    close();
  }}
>
  <header>
    <div>
      <h2 id="flash-title">{$tr('Flash map')}</h2>
      <small>{origin.load?.target} {$tr('· position')} {origin.position}</small>
    </div>
    <span class="spacer"></span>
    {#if map}<strong>{size(map.capacity)}</strong><span class="lock">
        {map.model === 'nor'
          ? map.locked
            ? $tr('Read-only profile')
            : $tr('Read/write profile')
          : map.locked
            ? $tr('Controller locked')
            : $tr('Controller unlocked')}
      </span>{/if}
    <button aria-label="{$tr('Close flash map')}" onclick={close}>{$tr('Close')}</button>
  </header>
  {#if error}<p role="alert">{error}</p>{/if}
  {#if stale}<p role="alert">{$tr('The board changed. Close and reopen this map.')}</p>
  {:else if map}
    {@const layout = map}
    {@const table = layout.partitions}
    <div class="map-body">
      <div class="summary">
        <strong>{units.length} {layout.model === 'u5' ? $tr('pages') : $tr('sectors')}</strong>
        <span><i></i>{$tr('All FF ·')} {units.filter((u) => u.blank).length}</span>
        <span><i class="stored"></i>{$tr('Data ·')} {units.filter((u) => !u.blank).length}</span>
        <span><i class="modified"></i>{$tr('Changed ·')} {units.filter((u) => u.changed).length}</span>
        <span><i class="active"></i>{$tr('Active ·')} {units.filter((u) => u.activity).length}</span>
        <span>{$tr('Write protected ·')} {units.filter((u) => u.protected).length}</span>
      </div>
      <FlashFiles {host} {origin} {layout} disabled={waiting || !!exporting || stale} {close} />
      <div class="tools">
        {#if table}
          <button aria-pressed={!partitions} onclick={() => (partitions = false)}>{$tr('Sectors')}</button>
          <button aria-pressed={partitions} onclick={() => (partitions = true)}>{$tr('Partitions')}</button>
        {/if}
        {#if partitions && table}
          <label>
            {$tr('Table offset')} <input
              aria-label="{$tr('Partition table offset')}"
              disabled={waiting || !!exporting}
              bind:value={tableAddress}
            />
          </label>
          <button onclick={scan} disabled={waiting || !!exporting}>{$tr('Scan')}</button>
        {:else}
          <label>
            {$tr('Show')} <select aria-label="{$tr('Flash filter')}" bind:value={filter} onchange={() => (page = 0)}>
              <option value="all">{$tr('All')}</option><option value="data">{$tr('Data')}</option><option value="blank">
                {$tr('All FF')}
              </option>
              <option value="changed">{$tr('Changed')}</option><option value="busy">{$tr('Active')}</option><option
                value="protected"
              >
                {$tr('Write protected')}
              </option>
            </select>
          </label>
          <input
            aria-label="{$tr('Find sector or page')}"
            placeholder="{$tr('Index or 0x address')}"
            bind:value={query}
            oninput={() => (page = 0)}
          />
          {#if table}
            <label>
              {$tr('Jump to')} <select aria-label="{$tr('Page within sector')}" bind:value={subpage}>
                {#each Array(16) as _, i}<option value={i}>
                    {$tr('Page')} {i} · +0x{hex(i * 256).slice(-3)}–{hex(i * 256 + 255).slice(-3)}
                  </option>{/each}
              </select>
            </label>
          {/if}
          <span class="spacer"></span>
          {#if matches.length > limit}
            <button aria-label="{$tr('Previous flash group')}" disabled={page === 0} onclick={() => page--}>‹</button>
            <span>{page + 1} / {Math.ceil(matches.length / limit)}</span>
            <button
              aria-label="{$tr('Next flash group')}"
              disabled={(page + 1) * limit >= matches.length}
              onclick={() => page++}
            >
              ›
            </button>
          {/if}
        {/if}
      </div>
      {#if table}
        <div class="caption">
          ESP-IDF · {hex(table.offset)} · {status[table.status]}{#if !partitions}
            {$tr('· 4 KiB sectors / 256 B pages')}{/if}
        </div>
      {/if}
      <div class="scroll">
        {#if partitions && table}
          {#if Number(tableAddress.trim()) !== table.offset || waiting}
            <p>{$tr('Scan the selected offset to view partitions.')}</p>
          {:else}
            {#each table.entries as p}
              {@const regionUnits = units.filter(
                (u) => u.offset < p.offset + p.size && u.offset + u.size > p.offset,
              )}
              <div class="entry partition">
                <button
                  class="view"
                  disabled={!jump || waiting || !!exporting}
                  aria-label={'View ' + p.label}
                  onclick={() => jump?.(p.offset, p.size)}
                >
                  <span>
                    <strong>{p.label}</strong> · {purpose(p)} · {p.kind
                      .toString(16)
                      .padStart(2, '0')}:{p.subtype.toString(16).padStart(2, '0')}
                    {#if p.flags & 1}
                      {$tr('· Encrypted flag')}{/if}{#if p.flags & 2}
                      {$tr('· Read-only flag')}{/if}
                    {#if regionUnits.some((u) => u.changed)}
                      {$tr('· Changed sector')}{/if}{#if regionUnits.some((u) => u.activity)}
                      {$tr('· Active sector')}{/if}
                  </span>
                  <code>{hex(p.offset)} – {hex(p.offset + p.size - 1)} · {size(p.size)}</code>
                </button>
                {@render exportButton(layout, p, p.label)}
              </div>
            {:else}<p>{$tr('Physical sectors remain available. Check the partition table offset.')}</p>{/each}
          {/if}
        {:else}
          {#each [...new Set(visible.map((u) => u.bank))] as bank}
            {#if bank !== null}<h3>Bank {bank}</h3>{/if}
            <div class="cards">
              {#each visible.filter((u) => u.bank === bank) as u}
                {@const label = unitName(u)}
                {@const start = layout.base + u.offset}
                {@const owner = table?.entries.find(
                  (p) => p.offset <= u.offset && u.offset < p.offset + p.size,
                )}
                <div
                  class="entry"
                  class:stored={!u.blank}
                  class:modified={u.changed}
                  class:active={!!u.activity}
                >
                  <button
                    class="view"
                    aria-label={'View ' + label}
                    disabled={!jump || !!exporting || waiting}
                    onclick={() => jump?.(start + (table ? subpage * 256 : 0), u.size)}
                  >
                    <span>
                      <strong>{layout.model === 'u5' ? `Page ${u.number}` : label}</strong> · {size(
                        u.size,
                      )}{#if layout.model === 'u5'}
                        · #{u.offset / u.size}{/if}
                    </span>
                    <code>{hex(start)} – {hex(start + u.size - 1)}</code>
                    <span>
                      {u.blank ? $tr('All FF') : $tr('Data')}{u.changed ? $tr('· Changed') : ''}{u.protected
                        ? $tr('· Protected')
                        : ''}{u.activity ? ' · ' + u.activity : ''}{owner ? ' · ' + owner.label : ''}
                    </span>
                    {#if table}<span>
                        {$tr('Pages')} {u.offset / 256}–{(u.offset + u.size) / 256 - 1} {$tr('· open')} {hex(
                          start + subpage * 256,
                        )}
                      </span>{/if}
                  </button>
                  {@render exportButton(layout, u, label)}
                </div>
              {/each}
            </div>
          {:else}<p>{$tr('No matching regions.')}</p>{/each}
        {/if}
      </div>
    </div>
  {/if}
  <footer aria-live="polite">
    {#if exporting}{exporting} {$tr('· Close to cancel')}{:else if waiting}{$tr('Reading Flash…')}{:else}{$tr('Select a region to preview 256 bytes. ↓ saves the complete region. Changed = different from load; all FF describes content, not erase history.')}{/if}
  </footer>
</dialog>

{#snippet exportButton(layout: FlashMap, item: FlashUnit | FlashPartition, label: string)}
  <button
    class="save"
    title={'Export ' + label + ' · ' + size(item.size) + ' BIN'}
    aria-label={'Export ' + label}
    disabled={waiting || !!exporting}
    onclick={() => save(layout, item, label)}
  >
    ↓
  </button>
{/snippet}

<style>
  dialog {
    color: var(--ink);
    background: var(--bg);
    width: min(1100px, 95vw);
    max-height: 90vh;
    border: 1px solid #465b67;
    border-radius: 12px;
    padding: 0;
    font:
      13px/1.45 system-ui,
      sans-serif;
    box-shadow: 0 18px 70px #0009;
  }
  dialog[open] {
    display: flex;
    flex-direction: column;
  }
  dialog::backdrop {
    background: #050a10ad;
  }
  header,
  .summary,
  .tools {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 10px;
    padding: 10px 16px;
  }
  header {
    background: var(--panel);
    border-bottom: 1px solid var(--line);
  }
  h2,
  h3 {
    margin: 0;
    font-weight: 600;
  }
  h2 {
    font-size: 18px;
  }
  h3 {
    font-size: 13px;
    margin: 8px 0;
    color: var(--accent);
  }
  .lock {
    border: 1px solid var(--line);
    padding: 4px 7px;
    border-radius: 5px;
  }
  .map-body {
    display: flex;
    flex-direction: column;
    min-height: 0;
  }
  .spacer {
    flex: 1;
  }
  small,
  .caption,
  footer,
  .summary span {
    color: var(--muted);
    font-size: 12px;
  }
  .tools {
    border-block: 1px solid var(--line);
    padding-block: 8px;
    background: #121e25;
  }
  input {
    width: 182px;
    max-width: 100%;
    font-family: var(--mono);
  }
  input::placeholder {
    color: var(--muted);
  }
  button[aria-pressed='true'] {
    color: var(--accent);
    border-color: var(--accent);
  }
  .caption,
  footer {
    padding: 8px 16px;
  }
  footer {
    border-top: 1px solid var(--line);
  }
  .summary {
    gap: 8px 20px;
  }
  .entry,
  i {
    --strip: #62747e;
  }
  .stored {
    --strip: #65bcd9;
  }
  .modified {
    --strip: #ffd078;
  }
  .active {
    --strip: #f3899a;
  }
  i {
    display: inline-block;
    width: 9px;
    height: 9px;
    margin-right: 5px;
    border-radius: 2px;
    background: var(--strip);
  }
  .scroll {
    overflow: auto;
    min-height: 80px;
    padding: 4px 16px 14px;
  }
  .cards {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(min(242px, 100%), 1fr));
    gap: 7px;
  }
  .entry {
    display: flex;
    min-width: 0;
    border-left: 4px solid var(--strip);
    background: var(--panel);
    border-radius: 5px;
  }
  .entry.partition {
    margin: 6px 0;
    border-color: var(--accent);
  }
  .entry button {
    background: transparent;
    border: none;
    padding: 8px 9px;
  }
  .entry .view {
    flex: 1;
    text-align: left;
    min-width: 0;
    display: grid;
    gap: 3px;
    color: var(--muted);
    overflow-wrap: anywhere;
  }
  .view strong {
    color: var(--ink);
  }
  .view code {
    font-size: 12px;
    color: #c8dce5;
    white-space: normal;
  }
  .entry .save {
    font-size: 17px;
    color: var(--accent);
    border-left: 1px solid var(--line);
    border-radius: 0 5px 5px 0;
  }
  p {
    margin: 12px 16px;
  }
  [role='alert'] {
    color: #ffb4ac;
  }
  @media (max-height: 530px), (max-width: 560px) {
    dialog[open],
    .map-body {
      display: block;
    }
    .scroll {
      overflow: visible;
    }
    header {
      position: sticky;
      top: 0;
      z-index: 1;
    }
  }
</style>
