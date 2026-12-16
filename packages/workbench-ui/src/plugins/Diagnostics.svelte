<script lang="ts">
  import { translate as tr } from '../locale';
  import { type PluginContext, type FaultHistory } from '@boardecho/protocol';
  import History from './FaultHistory.svelte';
  let { ctx }: { ctx: PluginContext } = $props();
  const host = $derived(ctx.host);
  const meta = $derived(ctx.view().meta);

  const onerror = $derived(ctx.error);
  import { download } from '../circuit';
  let filter = $state('');
  const { snapshot, firmware, kernelVersion, diagnostics, clear: onclear } = $derived(ctx.view());
  const generation = $derived(snapshot?.generation);
  const count = $derived(snapshot?.fault_count ?? 0);
  const open = $derived(ctx.view().tab === 'Diagnostics');
  let history = $state.raw<FaultHistory>();
  let issue = $state('');
  $effect(() => {
    const id = generation;
    issue = '';
    if (!open || id === undefined || !count) {
      history = undefined;
      return;
    }
    let live = true;
    host.inspect({ kind: 'fault_history', generation: id }).then(
      (data) => {
        if (live && !ctx.signal.aborted && data.generation === generation) history = data;
      },
      (err) => {
        if (live && !ctx.signal.aborted) issue = String(err);
      },
    );
    return () => {
      live = false;
    };
  });
  async function evidence() {
    try {
      const active = host.lastLoad,
        point = snapshot;
      if (!active || active.target !== meta.id || !point) throw Error('No loaded firmware');
      const identity =
        'boot_mode' in active
          ? {
              boot_mode: active.boot_mode,
              firmware_sha256: active.elf_sha256 ?? active.nor_sha256,
              rom_sha256: active.rom_sha256,
              wiring_sha256: active.wiring_sha256,
              flash_profile: active.flash_profile,
              board: active.board,
              execution_mode: active.execution_mode,
              openeth: active.openeth,
              psram_profile: active.psram_profile,
            }
          : await host.exportTranscript().then(({ board, firmware_sha256, recipe_sha256, part_modules }) => ({
              load_addr: active.load_addr,
              image_format: active.format,
              board,
              firmware_sha256,
              recipe_sha256,
              part_modules,
            }));
      const fault_history = point.fault_count
        ? await host.inspect({ kind: 'fault_history', generation: point.generation })
        : undefined;
      if (ctx.signal.aborted) return;
      if (
        fault_history &&
        (fault_history.total !== point.fault_count || fault_history.generation !== point.generation)
      )
        throw Error('Fault history changed. Pause and export again.');
      if (
        active !== host.lastLoad ||
        point.generation !== snapshot?.generation ||
        point.fault_count !== snapshot?.fault_count
      )
        throw Error('Session changed. Export again.');
      download('boardecho.evidence.json', {
        format: 'twinbench-evidence/1',
        target: active.target,
        firmware,
        kernel_version: kernelVersion,
        host: host.capabilities.mode,
        engine: host.capabilities.engine ?? 'wasm',
        ...identity,
        generation: point.generation,
        position: point.position,
        simulated_seconds: point.simulated_seconds,
        pc: point.pc,
        parts: point.parts,
        stop_reason: point.stop_reason,
        stop_evidence: point.stop_evidence,
        fault_history,
        visible_diagnostics: diagnostics,
      });
    } catch (e) {
      onerror(e);
    }
  }
</script>

{#if ctx.view().tab === 'Diagnostics'}
  <div class="dock-line">
    <strong>{$tr('Kernel diagnostics')}</strong><input
      aria-label="{$tr('Filter diagnostics')}"
      bind:value={filter}
      placeholder="{$tr('Filter source or detail')}"
    /><button onclick={() => onclear('Diagnostics')}>{$tr('Clear')}</button>
    <button disabled={!snapshot} onclick={evidence}>{$tr('Export evidence')}</button>
  </div>
  {#if count}
    {#if issue}<p class="readout">{$tr('Fault details unavailable:')} {issue}</p>
    {:else if history && history.generation === generation}
      {#key history.generation}<History {history} />{/key}
    {:else}<p class="readout">{$tr('Reading fault history…')}</p>{/if}
  {/if}
  {#if snapshot?.stop_evidence}<strong>{snapshot.stop_evidence.summary}</strong>
    <pre class="bench-evidence">{JSON.stringify(snapshot.stop_evidence, null, 2)}</pre>
  {:else if snapshot?.stop_reason && snapshot.state !== 'Running'}<pre class="bench-evidence">{JSON.stringify(
        snapshot.stop_reason,
        null,
        2,
      )}</pre>
  {:else if !count && !diagnostics.length}<p class="readout">{$tr('No diagnostics reported.')}</p>{/if}
  <small>
    {$tr('Evidence includes the loaded circuit and readings, not a replay or firmware image.')}{#if count}
      {$tr('Includes fault registers and symbols. Clear only clears messages; reset starts new history.')}{/if}
  </small>
  {#each diagnostics.filter((x) => JSON.stringify(x).toLowerCase().includes(filter.toLowerCase())) as d}<div
      class="diag"
    >
      <b>{d.kind}</b>
      {d.detail ?? JSON.stringify(d)} <small>{d.source} ×{d.occurrences ?? 1}</small>
    </div>{/each}
{/if}
