<script lang="ts">
  import { translate as tr } from '../locale';
  import { isEsp32S3Board, type PluginContext } from '@boardecho/protocol';
  let { ctx }: { ctx: PluginContext } = $props();
  const host = $derived(ctx.host);
  const meta = $derived(ctx.view().meta);
  const s3 = $derived(isEsp32S3Board(meta));
  const onerror = $derived(ctx.error);
  import { hex } from '../circuit';
  import DebugInspect from '../DebugInspect.svelte';
  const snapshot = $derived(ctx.view().snapshot);
  let coreId = $state(0),
    capture = $state.raw<{ generation: number; regs: Record<string, number>; at: number }>();
  const registers = $derived(capture && capture.generation === snapshot?.generation ? capture : undefined);
  async function readCore() {
    try {
      const id = coreId,
        generation = snapshot?.generation;
      const x = await host.inspect({ kind: 'core_registers', core_id: id });
      if (generation !== undefined && generation === snapshot?.generation && coreId === id) {
        capture = { generation, regs: x.registers, at: x.core.cursor.cycle };
      }
    } catch (e) {
      onerror(e);
    }
  }
</script>

{#if s3}
  <div class="dock-line">
    <strong>{$tr('CPU registers')}</strong><select
      aria-label="{$tr('CPU core')}"
      bind:value={coreId}
      onchange={() => (capture = undefined)}
    >
      <option value={0}>{$tr('Core 0')}</option><option value={1}>{$tr('Core 1')}</option>
    </select>
    <button onclick={readCore} disabled={!snapshot}>{$tr('Read registers')}</button>{#if registers}<small>
        {$tr('Captured at cycle')} {registers.at}
      </small>{/if}
  </div>
  {#if registers}<pre class="bench-evidence">{Object.entries(registers.regs)
        .map(([name, value]) => `${name} ${hex(value)}`)
        .join('    ')}</pre>{/if}
{:else}<DebugInspect {host} {onerror} />{/if}
