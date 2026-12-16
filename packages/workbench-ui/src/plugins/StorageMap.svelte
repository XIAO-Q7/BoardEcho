<script lang="ts">
  import { translate as tr } from '../locale';
  import { isEsp32S3Board, type PluginContext } from '@boardecho/protocol';
  import FlashMap from '../FlashMap.svelte';
  let { ctx }: { ctx: PluginContext } = $props();
  let opened = $state(false);
  const { snapshot: point, meta, controlled } = $derived(ctx.view());
  const available = $derived.by(() => {
    const load = ctx.host.lastLoad;
    return (
      !isEsp32S3Board(meta) ||
      (load && 'boot_mode' in load && load.boot_mode === 'flash_boot' && load.nor_capacity)
    );
  });
  const paused = $derived(
    !controlled && point && ['Paused', 'Ready', 'Finished', 'Failed'].includes(point.state),
  );
  $effect(() => {
    if (!paused) opened = false;
  });
  function jump(addr: number, size: number) {
    if (!point || !paused) return;
    const { generation, position } = point;
    opened = false;
    void ctx
      .call('memory.open', { addr, size, space: isEsp32S3Board(meta) ? 'nor' : 'cpu', generation, position })
      .catch((e) => {
        if (!ctx.signal.aborted) ctx.error(e);
      });
  }
</script>

{#if available}
  <button type="button" disabled={!paused} onclick={() => (opened = true)}>{$tr('Flash map')}</button>
  {#if !ctx.has('memory.open')}<small> {$tr('Enable a memory viewer to jump to bytes.')}</small>{/if}
  {#if opened && paused && point}
    <FlashMap
      host={ctx.host}
      {point}
      jump={ctx.has('memory.open') ? jump : undefined}
      close={() => (opened = false)}
    />
  {/if}
{/if}
