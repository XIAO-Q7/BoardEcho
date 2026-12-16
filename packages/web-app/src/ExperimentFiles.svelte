<script lang="ts">
  import { translate as tr } from '../../workbench-ui/src/locale';
  import { onDestroy } from 'svelte';
  import ReviewCase from './ReviewCase.svelte';
  import { download } from '@boardecho/workbench-ui';
  import {
    readExperiment,
    restoreExperiment,
    saveExperiment,
    type Draft,
    type Experiment,
    type ImageSource,
  } from './experiment';
  import type { BrowserWorkerHost } from './hosts';
  let {
    host,
    read,
    replace,
  }: {
    host: BrowserWorkerHost;
    read: (replace: boolean) => Draft;
    replace: (next: BrowserWorkerHost, image: ImageSource) => void;
  } = $props();
  let dialog: HTMLDialogElement, picker: HTMLInputElement;
  let draft = $state.raw<Draft>(),
    incoming = $state.raw<Experiment>(),
    local = $state<File>();
  let error = $state(''),
    embed = $state(false),
    flash = $state(false),
    recording = $state(false),
    busy = $state(false),
    opening = $state(false);
  let alive = true;
  onDestroy(() => {
    alive = false;
  });
  const needsFile = $derived(incoming && !incoming.firmware.sample && incoming.firmware.base64 === undefined);
  const message = (e: unknown) => (e instanceof Error ? e.message : String(e));
  async function show(file?: File) {
    if (busy) return;
    draft = undefined;
    incoming = undefined;
    local = undefined;
    embed = false;
    flash = false;
    recording = false;
    error = '';
    opening = !!file;
    picker.value = '';
    busy = true;
    dialog.showModal();
    try {
      const data = read(opening);
      if (file) incoming = await readExperiment(file);
      else {
        if (data.active && 'boot_mode' in data.active && data.active.boot_mode === 'flash_boot')
          throw Error('Use Flash map → Export Flash changes for SPI NOR. ROMs are never packaged.');
        if (!data.active || !data.source)
          throw Error('Load a built-in board and a supported firmware image first.');
        draft = data;
      }
    } catch (e) {
      error = message(e);
    } finally {
      busy = false;
    }
  }
  async function confirm() {
    if (busy) return;
    busy = true;
    error = '';
    try {
      if (draft) {
        const doc = await saveExperiment(host, draft, embed, recording, flash);
        if (!alive) return;
        download(`${doc.target}.tb.json`, doc);
      } else if (incoming) {
        const staged = await restoreExperiment(incoming, local);
        if (!alive) {
          staged.host.dispose();
          return;
        }
        replace(staged.host, staged.image);
      }
      dialog.close();
    } catch (e) {
      error = message(e);
    } finally {
      busy = false;
    }
  }
  function reset() {
    if (!alive || dialog?.open) return;
    draft = undefined;
    incoming = undefined;
    local = undefined;
    error = '';
  }
</script>

<button onclick={() => show()}>{$tr('Export experiment')}</button>
<button onclick={() => picker.click()}>{$tr('Open experiment')}</button>
<ReviewCase {host} {read} />
<input
  type="file"
  hidden
  accept=".json"
  aria-label="{$tr('Experiment file')}"
  bind:this={picker}
  onchange={(e) => {
    const file = e.currentTarget.files?.[0];
    if (file) void show(file);
  }}
/>
<dialog
  bind:this={dialog}
  aria-labelledby="experiment-title"
  onclose={reset}
  oncancel={(e) => {
    if (busy) e.preventDefault();
  }}
>
  <div class="eyebrow">{$tr('BoardEcho / Local file')}</div>
  <h2 id="experiment-title">{opening ? $tr('Open experiment') : $tr('Export experiment')}</h2>
  {#if draft?.source}
    <p>
      {$tr('Save the canvas draft, layout and keys with the loaded image identity. Starts from reset, not a memory snapshot.')}
    </p>
    <strong>{draft.circuit.target} · {draft.source.name}</strong>
    <code>SHA-256 · {draft.source.sha256.slice(0, 16)}…</code>
    <label><input disabled={busy} type="checkbox" bind:checked={embed} /> {$tr('Include firmware bytes')}</label>
    <small>
      {embed
        ? $tr('The file will contain your binary. Only share firmware you may distribute.')
        : draft.source.sample
          ? $tr('Uses the bundled example on this build.')
          : $tr('Keep your original image. You will need it to reopen the file.')}
    </small>
    {#if draft.circuit.target !== 'esp32s3'}
      <label>
        <input disabled={busy || recording} type="checkbox" bind:checked={flash} /> {$tr('Include Flash changes')}
      </label>
      <small>{$tr('Changed pages may contain private files and code. Opens at reset, not at the saved PC.')}</small>
      <label>
        <input disabled={busy || flash} type="checkbox" bind:checked={recording} /> {$tr('Include input recording')}
      </label>
      <small>{$tr('May contain private serial data. Requires matching active wiring.')}</small>
    {/if}
  {:else if incoming}
    <p>
      {$tr('Replace this browser session and its temporary tools. The board will not run until you press Run. Existing browser saves are not overwritten.')}
    </p>
    <strong>{incoming.target} · {incoming.firmware.name}</strong>
    {#if incoming.flash}<small>
        {$tr('Includes Flash changes. Restored pages may contain executable code.')}
      </small>{/if}
    <code>SHA-256 · {incoming.firmware.sha256.slice(0, 16)}…</code>
    <p>
      {incoming.transcript?.inputs.length ?? 0} {$tr('recorded inputs ·')} {incoming.firmware.base64 !== undefined
        ? $tr('Embedded binary')
        : incoming.firmware.sample
          ? $tr('Bundled example')
          : $tr('Separate firmware')}
    </p>
    {#if needsFile}<label>
        {$tr('Matching firmware')}<input
          type="file"
          disabled={busy}
          onchange={(e) => {
            local = e.currentTarget.files?.[0];
            error = '';
          }}
        />
      </label>{/if}
    <small>{$tr('Only restore experiments you trust. Checksums verify identity, not authorship.')}</small>
  {/if}
  {#if error}<p role="alert">{error}</p>{/if}
  <footer>
    <button disabled={busy} onclick={() => dialog.close()}>{$tr('Cancel')}</button>
    {#if draft || incoming}<button
        class="primary"
        disabled={busy || (!!needsFile && !local)}
        onclick={confirm}
      >
        {busy ? $tr('Checking…') : opening ? $tr('Restore experiment') : $tr('Download experiment')}
      </button>{/if}
  </footer>
</dialog>

<style>
  dialog {
    width: min(480px, 92vw);
    border: 1px solid #465c64;
    border-radius: 12px;
    background: var(--panel);
    color: var(--ink);
    font-size: 14px;
    padding: 22px;
    overflow-wrap: anywhere;
  }
  dialog::backdrop {
    background: #050e15bb;
  }
  h2 {
    margin: 6px 0 14px;
    font-size: 21px;
  }
  p {
    line-height: 1.5;
    color: #c1cfd3;
  }
  code,
  small {
    display: block;
    font-size: 12px;
    color: var(--muted);
    margin-top: 5px;
  }
  label {
    display: flex;
    gap: 6px;
    align-items: center;
    margin-top: 18px;
    flex-wrap: wrap;
  }
  input {
    max-width: 100%;
    accent-color: var(--accent);
  }
  footer {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 22px;
  }
  [role='alert'] {
    color: #ffb6a4;
  }
</style>
