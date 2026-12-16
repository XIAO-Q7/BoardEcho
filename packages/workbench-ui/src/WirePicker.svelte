<script lang="ts">
  import { untrack } from 'svelte';
  import type { BoardMeta, BoardNet, PartSchema } from '@boardecho/protocol';
  let {
    schema,
    id,
    meta,
    nets,
    connect,
  }: {
    schema: PartSchema;
    id: string;
    meta: BoardMeta;
    nets: BoardNet[];
    connect: (a: string, b: string) => Promise<void>;
  } = $props();
  let source = $state(untrack(() => schema.pins[0].name)),
    dest = $state('');
  const pin = $derived(`${id}.${source}`);
  const peers = $derived(nets.find((n) => n.pins.includes(pin))?.pins.filter((p) => p !== pin) ?? []);
  const label = (p: string) => meta.pins.find((x) => x.id === p)?.label ?? p;
</script>

<div class="wire-picker">
  <div class="eyebrow">Wiring</div>
  <label>
    Port<select aria-label="Part terminal" bind:value={source}>
      {#each schema.pins as p}<option value={p.name}>{p.name} · {p.direction}</option>{/each}
    </select>
  </label>
  <small>{peers.length ? 'On net: ' + peers.map(label).join(', ') : 'Not wired'}</small>
  <label>
    MCU<select aria-label="Connect to MCU pin" bind:value={dest}>
      <option value="">Choose pin</option>
      {#each meta.pins.filter((p) => schema.type !== 'signal_generator' || p.adc) as p}<option value={p.id}>
          {p.label}
        </option>{/each}
    </select>
  </label>
  <button disabled={!dest || peers.includes(dest)} onclick={() => connect(pin, dest)}>Connect pin</button>
</div>

<style>
  .wire-picker {
    margin-top: 12px;
    border-top: 1px solid var(--line);
    padding-top: 10px;
    overflow-wrap: anywhere;
  }
  .wire-picker select {
    max-width: 128px;
  }
  .wire-picker button {
    width: 100%;
    color: var(--accent);
  }
</style>
