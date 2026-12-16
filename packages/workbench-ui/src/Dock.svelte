<script lang="ts">
  import { translate as tr } from './locale';
  import { onDestroy, untrack } from 'svelte';
  import { PluginRegistry, type ToolView, type ToolPanel, type WorkbenchHost } from '@boardecho/protocol';
  import PluginManager from './plugins/PluginManager.svelte';
  import { builtins } from './plugins/builtins';
  let {
    host,
    mode,
    meta,
    firmware,
    kernelVersion,
    snapshot,
    controlled,
    uart,
    diagnostics,
    onclear,
    onerror,
    tab = $bindable('UART'),
    onreplay,
    dockTabs = $bindable(),
    pinActions = $bindable(),
  }: Omit<ToolView, 'clear' | 'replayed' | 'tab' | 'snapshot'> & {
    host: WorkbenchHost;
    mode: 'web' | 'vscode';
    snapshot?: ToolView['snapshot'];
    onclear: ToolView['clear'];
    onerror: (e: unknown) => void;
    tab?: string;
    onreplay: ToolView['replayed'];
    dockTabs: string[];
    pinActions: PluginRegistry['pinActions'];
  } = $props();
  const debug = 'Debug & Inspect';
  const preference = 'twinbench.disabled-tools.v1';
  let revision = $state(0);
  const view = (): ToolView => ({
    meta,
    firmware,
    kernelVersion,
    snapshot,
    controlled,
    uart,
    diagnostics,
    tab,
    clear: onclear,
    replayed: onreplay,
  });
  const registry = untrack(
    () =>
      new PluginRegistry(
        {
          host,
          view,
          open: (id) => {
            tab = id;
          },
          error: onerror,
        },
        () => {
          revision = untrack(() => revision) + 1;
        },
        () => revision,
      ),
  );
  function disabled(): string[] {
    try {
      const ids = JSON.parse(localStorage.getItem(preference) ?? '[]');
      return Array.isArray(ids) ? ids : [];
    } catch {
      return [];
    }
  }
  function save() {
    const ids = registry.plugins
      .filter((p) => !p.enabled && builtins.some((b) => b.id === p.id))
      .map((p) => p.id);
    try {
      localStorage.setItem(preference, JSON.stringify(ids));
    } catch {
      throw Error('Setting applied for this session only. Storage unavailable.');
    }
  }
  const off = disabled();
  export function hasCommand(id: string) {
    return registry.has(id);
  }
  export function call(id: string, arg: unknown) {
    return registry.call(id, arg);
  }
  for (const plugin of builtins) registry.install(plugin, !off.includes(plugin.id));
  onDestroy(() => registry.dispose());
  $effect(() => {
    revision;
    pinActions = registry.pinActions;
  });
  const plugins = $derived.by(() => {
    revision;
    return registry.plugins;
  });
  const panels = $derived.by(() => {
    revision;
    return registry.panels;
  });
  const visible = $derived(panels.filter((p) => !p.visible || p.visible(view())));
  const inspectors = $derived(visible.filter((p) => p.slot === 'inspect'));
  const docks = $derived(visible.filter((p) => p.slot === 'dock'));
  const tabs = $derived(
    [...docks, ...(inspectors.length ? [{ id: debug, title: debug, order: 30, badge: undefined }] : [])].sort(
      (a, b) => (a.order ?? 100) - (b.order ?? 100),
    ),
  );
  $effect(() => {
    const ids = tabs.map((p) => p.id);
    if (untrack(() => dockTabs).join(' ') !== ids.join(' ')) dockTabs = ids;
    if (tab && !ids.includes(tab)) tab = ids[0] ?? '';
  });
  function render(root: HTMLElement, panel: ToolPanel) {
    try {
      const destroy = untrack(() => registry.mount(panel, root));
      return { destroy };
    } catch (e) {
      root.textContent = `${panel.title}: ${e}`;
      root.setAttribute('role', 'alert');
    }
  }
</script>

<section class="dock">
  <nav>
    {#each tabs as t (t.id)}
      {@const badge = t.badge?.(view())}
      <button
        aria-label={$tr(t.title)}
        class:active={tab === t.id}
        onclick={() => (tab = tab === t.id ? '' : t.id)}
      >
        {$tr(t.title)}{#if badge}<small>{badge}</small>{/if}
      </button>
    {/each}
    <span class="grow"></span>
    <PluginManager {registry} {plugins} web={mode === 'web'} {save} />
    <button
      aria-label="{$tr('Collapse observation dock')}"
      disabled={!tabs.length}
      onclick={() => (tab = tab ? '' : tabs[0].id)}
    >
      {tab ? '⌄' : '⌃'}
    </button>
  </nav>
  <div hidden={!tab} class="dock-content">
    {#key meta.id}
      {#each docks as p (p)}
        {#if p.keepAlive || tab === p.id}<div
            hidden={p.id !== tab}
            data-panel={p.id}
            use:render={p}
          ></div>{/if}
      {/each}
      {#if tab === debug}
        {#if snapshot && host.lastLoad?.target === meta.id}
          {#key snapshot.generation}
            {#each inspectors as p (p)}<div data-panel={p.id} use:render={p}></div>{/each}
          {/key}
        {:else}<p class="readout">{$tr('Load firmware to inspect this board.')}</p>{/if}
      {/if}
    {/key}
  </div>
</section>
