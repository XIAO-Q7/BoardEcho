<script lang="ts">
  import { translate as tr } from './locale';
  import type { Params } from './part-config';
  let { params, rgb, compact = false }: { params: Params; rgb?: string; compact?: boolean } = $props();
  // Only allocate the visible corner, even while a number field contains invalid input.
  const bounded = (v: unknown, fallback: number, max: number) =>
    Math.min(max, Math.max(0, Math.floor(Number(v ?? fallback)) || 0));
  const count = $derived(bounded(params.count, 1, 4096));
  const cols = $derived(bounded(params.cols, 0, 256) || Math.max(count, 1));
  const rows = $derived(Math.ceil(count / cols));
  const visibleCols = $derived(Math.min(cols, params.cols ? 8 : 12));
  const visibleRows = $derived(Math.min(rows, 8));
  const dx = $derived(Math.min(bounded(params.col_offset, 0, 255), 2)),
    dy = $derived(Math.min(bounded(params.row_offset, 0, 255), 2));
  const colors = $derived(rgb?.split(','));
</script>

<div class="layout" class:compact style:--cols={visibleCols + dx}>
  {#each Array(visibleRows + dy) as _, y}
    {@const r = y - dy}
    {@const reverse = r >= 0 && !!params.serpentine && r % 2 === 1}
    <div class="row">
      {#if !compact}<span class="arrow">{r < 0 ? '·' : reverse ? '←' : '→'}</span>{/if}
      {#each Array(visibleCols + dx) as _, x}
        {@const col = x - dx}
        {@const i = r * cols + (reverse ? cols - 1 - col : col)}
        {@const offset = r < 0 || col < 0}
        {@const active = !offset && i < count}
        <span
          class="cell"
          class:offset
          class:active
          class:sample={!compact && active}
          style:--pixel={colors?.[i] ? '#' + colors[i] : '#19282b'}
          title={offset ? $tr('Alignment offset') : active ? 'LED ' + i : $tr('Unused')}
          data-index={active ? i : undefined}
        >
          {!compact && active ? i : ''}
        </span>
      {/each}
    </div>
  {/each}
</div>
{#if !compact}
  <div class="legend"><i></i> {$tr('LED index')} <i class="dashed"></i> {$tr('Offset')}</div>
  <small>
    {cols} × {rows}
    {params.cols
      ? $tr('matrix')
      : $tr('strip')}{#if visibleCols < cols || visibleRows < rows || dx !== Number(params.col_offset) || dy !== Number(params.row_offset)}
      {$tr('· cropped preview')}{/if}
  </small>
{/if}

<style>
  .layout {
    display: grid;
    gap: 4px;
    width: 100%;
    margin: auto;
  }
  .row {
    display: grid;
    grid-template-columns: 14px repeat(var(--cols), minmax(0, 1fr));
    gap: 4px;
    align-items: center;
  }
  .cell {
    display: grid;
    place-items: center;
    aspect-ratio: 1;
    max-height: 34px;
    min-height: 9px;
    border-radius: 3px;
    font: 10px var(--mono);
    color: #b5eddb;
  }
  .active {
    border: 1px solid #53686e;
    background: var(--pixel);
  }
  .sample {
    background: #214137;
    border-color: #487e69;
  }
  .offset {
    border: 1px dashed #47606b;
    background: #151f27;
  }
  .arrow {
    color: #81c7ba;
    font: 13px var(--mono);
  }
  .compact {
    width: max-content;
    gap: 2px;
  }
  .compact .row {
    grid-template-columns: repeat(var(--cols), 8px);
    gap: 2px;
  }
  .compact .cell {
    min-height: 8px;
    border-radius: 2px;
  }
  .legend {
    display: flex;
    align-items: center;
    gap: 6px;
    color: #aabdc1;
    font-size: 11px;
    margin: 20px 0 6px;
  }
  .legend i {
    width: 9px;
    height: 9px;
    background: #214137;
    border: 1px solid #487e69;
  }
  .legend .dashed {
    margin-left: 10px;
    background: transparent;
    border: 1px dashed #738892;
  }
  small {
    color: #92a9b0;
    font: 11px var(--mono);
  }
</style>
