<script lang="ts">
  import { translate as tr } from '../locale';
  import { type TranscriptBundle, type PluginContext } from '@boardecho/protocol';
  let { ctx }: { ctx: PluginContext } = $props();
  const host = $derived(ctx.host);

  const onerror = $derived(ctx.error);
  import { download } from '../circuit';
  const { snapshot, controlled, replayed: onreplay } = $derived(ctx.view());
  let bundle: TranscriptBundle | undefined = $state.raw(),
    force = $state(false),
    summary = $state('');
  async function record(save = false) {
    try {
      bundle = await host.exportTranscript();
      summary = 'Captured at logical input positions';
      if (!ctx.signal.aborted && save) download('boardecho.transcript.json', bundle);
    } catch (e) {
      onerror(e);
    }
  }
  async function replay() {
    if (!bundle) return;
    try {
      await host.loadTranscript(bundle, force);
      if (ctx.signal.aborted) return;
      onreplay(bundle);
      await host.run();
      summary = force ? 'Forced replay · identity checks skipped' : 'Replaying from position 0';
    } catch (e) {
      summary = (e as Error).message;
    }
  }
</script>

{#if ctx.view().tab === 'Replay'}
  <div class="dock-line">
    <strong>{$tr('Deterministic input replay')}</strong><button onclick={() => record()}>
      {$tr('Capture summary')}
    </button><button onclick={() => record(true)}>{$tr('Export transcript')}</button><label class="file-btn">
      {$tr('Import transcript')}<input
        type="file"
        accept=".json"
        onchange={async (e) => {
          const f = e.currentTarget.files?.[0];
          if (!f) return;
          e.currentTarget.value = '';
          bundle = undefined;
          force = false;
          try {
            const doc = JSON.parse(await f.text());
            if (
              doc?.format_version !== 1 ||
              typeof doc.target !== 'string' ||
              typeof doc.firmware_sha256 !== 'string' ||
              !Array.isArray(doc.inputs) ||
              !Array.isArray(doc.board?.parts) ||
              !Array.isArray(doc.board?.nets)
            )
              throw Error('Unexpected transcript format');
            bundle = doc;
            summary = 'Imported transcript';
          } catch {
            summary = 'Choose a BoardEcho transcript JSON from Export transcript, not a circuit file.';
          }
        }}
      />
    </label>
    <label><input type="checkbox" bind:checked={force} /> {$tr('Force mismatch')}</label><button
      disabled={!bundle || controlled || !snapshot}
      onclick={replay}
    >
      {$tr('Replay inputs')}
    </button>
  </div>
  <p class="readout" role="status" data-testid="replay-status">
    {summary || $tr('Inputs are recorded automatically.')}{#if bundle}
      · {bundle.inputs.length} {$tr('inputs ·')} {bundle.target} · SHA-256 {bundle.firmware_sha256.slice(0, 12)}…{/if}
  </p>{/if}
