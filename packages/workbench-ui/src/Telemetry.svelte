<script lang="ts">
  import { translate as tr } from './locale';
  import type { PartControlSchema, Scalar } from '@boardecho/protocol';
  let {
    values,
    controls = [],
    send,
  }: {
    values: Record<string, Scalar>;
    controls?: PartControlSchema[];
    send: (key: string, value: Scalar) => void;
  } = $props();
  // Optional monochrome page data from the device view. This is a read-only
  // rendering convention, independent of the controller and wire protocol.
  const bitmap = $derived(
    typeof values.mono128x64 === 'string' && /^[a-f0-9]{2048}$/i.test(values.mono128x64)
      ? values.mono128x64
      : undefined,
  );
  let canvas = $state<HTMLCanvasElement>();
  $effect(() => {
    const ctx = canvas?.getContext('2d');
    if (!ctx || !bitmap) return;
    const im = ctx.createImageData(128, 64);
    for (let i = 0; i < 1024; i++) {
      const bits = parseInt(bitmap.slice(i * 2, i * 2 + 2), 16);
      for (let j = 0; j < 8; j++) {
        const off = ((i >> 7) * 1024 + (i & 127) + 128 * j) * 4;
        const lit = bits & (1 << j);
        im.data[off] = lit ? 151 : 5;
        im.data[off + 1] = lit ? 239 : 14;
        im.data[off + 2] = lit ? 255 : 23;
        im.data[off + 3] = 255;
      }
    }
    ctx.putImageData(im, 0, 0);
  });
</script>

{#if bitmap}<canvas width="128" height="64" aria-label="{$tr('Monochrome display')}" bind:this={canvas}></canvas>{/if}
<div class="readout">
  {#each Object.entries(values).filter(([key]) => !bitmap || key !== 'mono128x64') as [key, value]}
    <div data-field={key}><span>{key}</span><b>{String(value)}</b></div>
  {:else}
    <small>{$tr('Waiting for simulation')}</small>
  {/each}
</div>
{#if controls.length}<div class="controls nodrag nopan">
    {#each controls as c}
      {#if c.kind === 'button'}<button onclick={() => send(c.key, true)}>{c.label}</button>
      {:else if c.kind === 'toggle'}<label>
          <input
            type="checkbox"
            checked={Boolean(values[c.key] ?? c.default)}
            onchange={(e) => send(c.key, e.currentTarget.checked)}
          />{c.label}
        </label>
      {:else}<label>
          {c.label}<input
            type="range"
            min={c.min}
            max={c.max}
            step={c.step}
            value={Number(values[c.key] ?? c.default ?? c.min ?? 0)}
            onchange={(e) => send(c.key, e.currentTarget.valueAsNumber)}
          />{c.unit ?? ''}
        </label>
      {/if}
    {/each}
  </div>{/if}

<style>
  canvas {
    width: 192px;
    height: 96px;
    image-rendering: pixelated;
    margin: 4px 0;
  }
  .readout {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 4px;
    width: 100%;
    text-align: left;
  }
  .readout div {
    background: #152c32;
    border-left: 2px solid #399c93;
    border-radius: 3px;
    padding: 4px 7px;
    min-width: 0;
  }
  .readout span {
    display: block;
    color: #9eb8bc;
    font: 9px/1.3 monospace;
    overflow-wrap: anywhere;
  }
  .readout b {
    display: block;
    color: #bcf9d8;
    font: 600 13px/1.4 monospace;
    overflow-wrap: anywhere;
  }
  .controls {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    align-items: center;
    margin-top: 6px;
  }
  .controls label {
    display: flex;
    align-items: center;
    gap: 3px;
    font-size: 10px;
  }
  .controls button {
    font-size: 10px;
    padding: 4px 7px;
  }
</style>
