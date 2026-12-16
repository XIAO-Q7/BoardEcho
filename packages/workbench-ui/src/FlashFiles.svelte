<script lang="ts">
  import { translate as tr } from './locale';
  import { onDestroy } from 'svelte';
  import type { FlashChange, FlashMap, FlashPoint, WorkbenchHost } from '@boardecho/protocol';
  import { download, hex } from './circuit';

  let {
    host,
    origin,
    layout,
    disabled,
    close,
  }: {
    host: WorkbenchHost;
    origin: FlashPoint;
    layout: FlashMap;
    disabled: boolean;
    close: () => void;
  } = $props();
  let picker = $state<HTMLInputElement>();
  let pending = $state.raw<{ change: FlashChange; note: string }>();
  let busy = $state(false),
    error = $state(''),
    erase = $state(false);
  let alive = true;
  onDestroy(() => {
    alive = false;
  });
  const readOnly = $derived(layout.model === 'nor' && layout.locked);
  const active = $derived(layout.units.some((u) => u.activity));
  const locked = $derived(disabled || busy || active);
  async function work(fn: () => Promise<void>) {
    if (locked) return;
    busy = true;
    error = '';
    try {
      await fn();
    } catch (e) {
      error = (e as Error).message;
      pending = undefined;
    } finally {
      busy = false;
    }
  }
  function ask(change: FlashChange, note: string) {
    error = '';
    if (alive && !disabled) pending = { change, note };
  }
  function open(file?: File) {
    if (picker) picker.value = '';
    if (!file) return;
    return work(async () => {
      if (file.size > 24 * 1024 * 1024) throw Error('Flash file exceeds 24 MiB.');
      const media = JSON.parse(await file.text());
      if (media?.format !== 'twinbench.flash' || media.version !== 1 || !Array.isArray(media.pages))
        throw Error('Choose a BoardEcho .tbflash.json file.');
      ask(
        { action: 'restore', media },
        `Replace Flash from ${file.name}? Only import trusted files. Pages may contain executable code.`,
      );
    });
  }
  function save() {
    return work(async () => {
      const media = await host.exportFlash(origin);
      if (alive && !disabled)
        download(`${media.identity.target}-${media.sha256.slice(0, 12)}.tbflash.json`, media);
    });
  }
</script>

<div class="media">
  {#if active}
    <span>{$tr('Flash busy or staging. Run until writing finishes, then pause and reopen.')}</span>
  {:else if pending}
    {@const plan = pending}
    <span>{plan.note} {$tr('This resets the board and discards unsaved changes.')}</span>
    <button disabled={locked} onclick={() => (pending = undefined)}>{$tr('Cancel')}</button>
    <button
      class="danger"
      disabled={locked}
      onclick={() =>
        work(async () => {
          await host.applyFlash(origin, plan.change);
          if (alive) close();
        })}
    >
      {$tr('Confirm & reset')}
    </button>
  {:else if erase}
    <label>
      {$tr('Erase one unit')}
      <select
        aria-label="{$tr('Erase unit')}"
        disabled={locked}
        onchange={(e) => {
          const unit = layout.units[Number(e.currentTarget.value)];
          if (!unit || unit.protected) return;
          erase = false;
          ask(
            { action: 'erase', offset: unit.offset },
            `Erase ${hex(layout.base + unit.offset)} – ${hex(layout.base + unit.offset + unit.size - 1)} to FF? This can erase boot code.`,
          );
        }}
      >
        <option disabled selected value="">{$tr('Choose address…')}</option>
        {#each layout.units as unit, i}
          <option value={i} disabled={unit.protected}>
            {hex(layout.base + unit.offset)} · {unit.size / 1024} KiB{unit.changed ? $tr('· Changed') : ''}
          </option>
        {/each}
      </select>
    </label>
    <button onclick={() => (erase = false)}>{$tr('Cancel')}</button>
  {:else}
    <button disabled={locked} onclick={save}>{$tr('Export Flash changes')}</button>
    {#if !readOnly}
      <button disabled={locked} onclick={() => picker?.click()}>{$tr('Import Flash')}</button>
      <input
        hidden
        type="file"
        aria-label="{$tr('Flash file')}"
        accept=".json"
        bind:this={picker}
        onchange={(event) => open(event.currentTarget.files?.[0])}
      />
      {#if layout.model !== 'nor'}
        <button
          disabled={locked}
          onclick={() =>
            ask(
              { action: 'reflash' },
              'Rewrite only the original firmware segments? Data outside those spans stays.',
            )}
        >
          {$tr('Reflash firmware')}
        </button>
      {/if}
      <button disabled={locked} onclick={() => (erase = true)}>{$tr('Erase unit…')}</button>
      <button
        disabled={locked}
        onclick={() =>
          ask(
            { action: 'factory' },
            'Restore the original loaded image and discard all subsequent Flash changes?',
          )}
      >
        {$tr('Factory restore')}
      </button>
    {/if}
    <small>{$tr('Changed pages may include code and private files. Keep the original image.')}</small>
  {/if}
  {#if busy}<span role="status">{$tr('Checking Flash…')}</span>{/if}
  {#if error}<span role="alert">{error}</span>{/if}
</div>

<style>
  .media {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
    padding: 4px 16px 10px;
    overflow-wrap: anywhere;
    border-bottom: 1px solid var(--line);
  }
  .danger,
  [role='alert'] {
    color: #ff9988;
  }
  small {
    opacity: 0.85;
  }
  select {
    max-width: 100%;
  }
</style>
