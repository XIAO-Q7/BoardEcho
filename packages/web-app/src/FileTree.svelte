<script lang="ts">
  import { translate as tr } from '../../workbench-ui/src/locale';
  let {
    files,
    selected,
    onopen,
    onrefresh,
  }: { files: string[]; selected: string; onopen: (p: string) => void; onrefresh: () => void } = $props();
  type Folder = { folders: Map<string, Folder>; files: { name: string; path: string }[] };
  const folder = (): Folder => ({ folders: new Map(), files: [] });
  let filter = $state('');
  const tree = $derived.by(() => {
    const root = folder();
    for (const path of files.filter((p) => p.toLowerCase().includes(filter.toLowerCase()))) {
      let node = root;
      const parts = path.split('/');
      for (const name of parts.slice(0, -1)) {
        if (!node.folders.has(name)) node.folders.set(name, folder());
        node = node.folders.get(name)!;
      }
      node.files.push({ name: parts.at(-1)!, path });
    }
    return root;
  });
</script>

{#snippet branch(dir: Folder)}
  {#each dir.folders as [name, sub]}<details open>
      <summary>{name}/</summary>{@render branch(sub)}
    </details>{/each}
  {#each dir.files as f}<button
      title={f.path}
      class:active={selected === f.path}
      onclick={() => onopen(f.path)}
    >
      {f.name}
    </button>{/each}
{/snippet}
<aside class="tree">
  <header>
    <div class="eyebrow">{$tr('Workspace files')}</div>
    <button aria-label="{$tr('Refresh files')}" onclick={onrefresh}>↻</button>
  </header>
  <input placeholder="{$tr('Filter files…')}" aria-label="{$tr('Filter workspace files')}" bind:value={filter} />
  <select
    aria-label="{$tr('Workspace firmware')}"
    value=""
    onchange={(e) => {
      const p = e.currentTarget.value;
      e.currentTarget.value = '';
      if (p) onopen(p);
    }}
  >
    <option value="">
      {$tr('Load workspace firmware…')}
    </option>{#each files.filter((p) => /\.(elf|hex|bin)$/i.test(p)) as p}<option value={p}>
        {p}
      </option>{/each}
  </select>
  {@render branch(tree)}
</aside>
