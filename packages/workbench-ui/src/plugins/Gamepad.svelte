<script lang="ts">
  import { translate as tr } from '../locale';
  import { onMount, tick } from 'svelte';
  import type { Frame, PluginContext } from '@boardecho/protocol';
  import DisplayCanvas from '../DisplayCanvas.svelte';

  let { ctx }: { ctx: PluginContext } = $props();
  let frame = $state.raw<Frame>();
  let pad: HTMLElement;
  let busy = $state(false);
  const view = $derived(ctx.view());
  const running = $derived(view.snapshot?.state === 'Running');
  const enabled = $derived(!view.controlled && !busy && running && view.tab === 'Gamepad');
  const directions = [
    ['Up', '↑', 'w'],
    ['Left', '←', 'a'],
    ['Down', '↓', 's'],
    ['Right', '→', 'd'],
  ];
  onMount(() => {
    ctx.open('Gamepad');
    void tick().then(() => {
      if (!ctx.signal.aborted && ctx.view().tab === 'Gamepad') pad.scrollIntoView({ block: 'nearest' });
    });
    return ctx.host.onFrame((f) => {
      if (f.part === 'lcd') frame = f;
    });
  });
  async function run() {
    if (view.controlled || busy || running) return;
    const point = view.snapshot;
    busy = true;
    try {
      await ctx.host.setSpeed(1);
      if (
        ctx.signal.aborted ||
        !point ||
        point.generation !== ctx.view().snapshot?.generation ||
        ctx.view().controlled
      )
        return;
      if (point.state === 'Paused' || point.position > 0) await ctx.host.resume();
      else await ctx.host.run();
      await tick();
      pad?.focus();
    } catch (e) {
      if (!ctx.signal.aborted) ctx.error(e);
    } finally {
      busy = false;
    }
  }
  async function send(text: string) {
    if (!enabled) return;
    const generation = view.snapshot?.generation;
    try {
      // Max can run many seconds of a sleeping firmware in one display frame.
      if (text === 'p' && view.snapshot?.target_speed === 'max') await ctx.host.setSpeed(1);
      if (!ctx.signal.aborted && enabled && generation === ctx.view().snapshot?.generation) {
        await ctx.host.sendInput({ kind: 'uart_rx', component: 'usart1', text });
      }
    } catch (e) {
      if (!ctx.signal.aborted) ctx.error(e);
    }
  }
  function key(e: KeyboardEvent) {
    if (
      !enabled ||
      e.altKey ||
      e.metaKey ||
      e.ctrlKey ||
      e.isComposing ||
      e.defaultPrevented ||
      !pad?.getClientRects().length
    )
      return;
    if (
      e.target instanceof Element &&
      e.target.closest('input, textarea, select, [contenteditable], dialog, [role="textbox"]')
    )
      return;
    if (e.target instanceof Element && e.target.closest('.svelte-flow')) return;
    const dir = directions.find(
      ([name, , letter]) => e.key === 'Arrow' + name || e.key.toLowerCase() === letter,
    );
    const text = e.key === ' ' ? 'p' : dir?.[2];
    if (!text || (e.key === ' ' && e.target instanceof HTMLButtonElement && !pad.contains(e.target))) return;
    e.preventDefault();
    if (!e.repeat) void send(text);
  }
</script>

<svelte:window onkeydown={key} />
<section class="gamepad" aria-label="{$tr('Gamepad controls')}" tabindex="-1" bind:this={pad}>
  <div class="screen">
    {#if frame && frame.generation === view.snapshot?.generation}
      <DisplayCanvas {frame} />
    {:else}<span>{$tr('ST7789 · waiting for firmware')}</span>{/if}
  </div>
  <div class="controls">
    <div class="label">{$tr('USART1 · GAMEPAD')}</div>
    <div class="keys">
      {#each directions as [name, arrow, letter]}
        <button aria-label={'Steer ' + name.toLowerCase()} disabled={!enabled} onclick={() => send(letter)}>
          {arrow}
        </button>
      {/each}
    </div>
    {#if running}
      <button class="primary" disabled={!enabled} onclick={() => send('p')}>{$tr('Play / Pause')}</button>
      {#if view.snapshot?.target_speed === 'max'}<small>{$tr('Play switches Max to 1×.')}</small>{/if}
    {:else}
      <button
        class="primary"
        disabled={view.controlled ||
          busy ||
          !['Ready', 'Paused'].includes(view.snapshot?.state ?? '') ||
          !!view.snapshot?.stop_evidence}
        onclick={run}
      >
        {view.snapshot?.state === 'Paused' ? $tr('Continue') : $tr('Run')} {$tr('at 1×')}
      </button>
    {/if}
    <small>{$tr('Arrows or WASD · steer')}<br />{$tr('Space · play, pause, retry')}</small>
  </div>
</section>

<style>
  .gamepad {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: clamp(14px, 4vw, 52px);
    flex-wrap: wrap;
    padding: 12px 0;
    outline: none;
  }
  .screen {
    display: grid;
    place-items: center;
    width: min(100%, 384px, 53vh);
    aspect-ratio: 96/76;
    background: #07131f;
    box-shadow:
      0 0 0 5px #24323c,
      0 0 0 6px var(--line);
    border-radius: 4px;
    overflow: hidden;
  }
  .screen :global(canvas) {
    width: 100% !important;
    display: block;
  }
  .screen span,
  .controls small {
    color: var(--muted);
    font-size: 12px;
  }
  .controls {
    display: grid;
    gap: 10px;
    text-align: center;
    justify-items: center;
  }
  .controls .label {
    color: var(--accent);
  }
  .keys {
    display: grid;
    grid-template-columns: repeat(3, 48px);
    gap: 5px;
  }
  .keys button {
    height: 44px;
    font-size: 21px;
    touch-action: manipulation;
  }
  .keys button:first-child {
    grid-column: 2;
  }
  .keys button:nth-child(2) {
    grid-column: 1;
  }
  .keys button:active {
    background: #416452;
  }
  .controls .primary {
    width: 100%;
    min-height: 38px;
    touch-action: manipulation;
  }
</style>
