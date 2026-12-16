<script lang="ts">
  import { translate as tr } from '../locale';
  import { TOOL_SDK, type PluginRegistry } from '@boardecho/protocol';
  import { builtins } from './builtins';
  let {
    registry,
    plugins,
    web,
    save,
  }: { registry: PluginRegistry; plugins: PluginRegistry['plugins']; web: boolean; save: () => void } =
    $props();
  let dialog: HTMLDialogElement;
  let message = $state('');
  let loading = $state(false);
  const bundled = (id: string) => builtins.some((b) => b.id === id);
  function change(f: () => void) {
    message = '';
    try {
      f();
      save();
    } catch (e) {
      message = String(e);
    }
  }
  async function load(file: File) {
    message = '';
    loading = true;
    const url = URL.createObjectURL(new Blob([file], { type: 'text/javascript' }));
    try {
      const mod = await import(/* @vite-ignore */ url);
      registry.install(mod.default);
    } catch (e) {
      message = `${file.name}: ${e}`;
    } finally {
      URL.revokeObjectURL(url);
      loading = false;
    }
  }
</script>

<button
  onclick={() => {
    message = '';
    dialog.showModal();
  }}
>
  {$tr('Plugins')}
</button>
<dialog bind:this={dialog} aria-labelledby="plugins-title" class="tools">
  <header>
    <div>
      <small>{$tr('WORKBENCH · SDK')} {TOOL_SDK}</small>
      <h2 id="plugins-title">{$tr('Plugins')}</h2>
    </div>
    <button aria-label="{$tr('Close plugins')}" onclick={() => dialog.close()}>{$tr('Close')}</button>
  </header>
  <div class="list">
    {#each plugins as plugin (plugin.id)}
      <div class="plugin" data-plugin={plugin.id}>
        <div class="identity">
          <strong>{bundled(plugin.id) ? $tr(plugin.title) : plugin.title}</strong> <small>v{plugin.version}</small><br /><small>
            {bundled(plugin.id) ? $tr('Built-in') : $tr('Local')} · {plugin.id}
          </small>
        </div>
        <button
          class:enabled={plugin.enabled}
          aria-label={$tr(plugin.enabled ? 'Disable' : 'Enable') + ' ' + (bundled(plugin.id) ? $tr(plugin.title) : plugin.title)}
          onclick={() =>
            change(() => (plugin.enabled ? registry.disable(plugin.id) : registry.enable(plugin.id)))}
        >
          {plugin.enabled ? $tr('Disable') : $tr('Enable')}
        </button>
        {#if !bundled(plugin.id)}<button
            aria-label={$tr('Uninstall') + ' ' + plugin.title}
            onclick={() => change(() => registry.remove(plugin.id))}
          >
            {$tr('Uninstall')}
          </button>{/if}
      </div>
    {/each}
  </div>
  {#if web}
    <p>
      {$tr('Load only code you trust. Local plugins run without a sandbox and can access workbench data and controls. Reloading the page removes local modules.')}
    </p>
    <label class="file-btn">
      {loading ? $tr('Loading…') : $tr('+ Load local plugin')}<input
        type="file"
        accept=".mjs,.js"
        aria-label="{$tr('Load local plugin')}"
        disabled={loading}
        onchange={(e) => {
          const file = e.currentTarget.files?.[0];
          e.currentTarget.value = '';
          if (file) void load(file);
        }}
      />
    </label>
    <small>{$tr('Single ES module · .mjs / .js')}</small>
  {:else}<p>{$tr('Local module loading is available in the browser workbench.')}</p>{/if}
  {#if message}<p role="alert">{message}</p>{/if}
</dialog>

<style>
  .tools {
    width: min(540px, 94vw);
    max-height: 85vh;
    overflow: auto;
    padding: 18px;
    border: 1px solid var(--line);
    border-radius: 10px;
    background: var(--panel);
    color: inherit;
    font-size: 13px;
    box-shadow: 0 24px 80px #0009;
  }
  .tools::backdrop {
    background: #050a10b8;
  }
  .tools h2 {
    margin: 3px 0 0;
    font-size: 19px;
  }
  .tools header,
  .plugin {
    display: flex;
    align-items: center;
    gap: 8px;
    justify-content: space-between;
    flex-wrap: wrap;
  }
  .tools header small,
  .tools .enabled {
    color: var(--accent);
  }
  .list {
    margin: 12px 0;
    border-top: 1px solid var(--line);
  }
  .plugin {
    padding: 9px 0;
    border-bottom: 1px solid var(--line);
  }
  .identity {
    flex: 1;
    min-width: 125px;
    line-height: 1.5;
    overflow-wrap: anywhere;
  }
  .tools p {
    line-height: 1.5;
    color: #c6d2da;
    overflow-wrap: anywhere;
  }
  .tools p[role='alert'] {
    color: #ffb3a1;
  }
  .tools .file-btn {
    margin-right: 8px;
  }
</style>
