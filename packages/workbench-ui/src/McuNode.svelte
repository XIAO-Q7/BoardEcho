<script lang="ts">
  import { translate as tr } from './locale';
  import { Handle, Position, useUpdateNodeInternals } from '@xyflow/svelte';
  import { getContext, tick } from 'svelte';
  import { isEsp32S3Board } from '@boardecho/protocol';
  import type { BoardMeta, PinMeta } from '@boardecho/protocol';
  import type { CanvasContext } from './circuit';
  let { id, data }: { id: string; data: { meta: BoardMeta; used: string[]; left: string[] } } = $props();
  const cx = getContext<CanvasContext>('tb-circuit'),
    update = useUpdateNodeInternals();
  let port = $state(''),
    all = $state(false),
    query = $state(''),
    hover = $state(''),
    level = $state('');
  const ports = $derived([...new Set(data.meta.pins.map((p) => p.port))]);
  const pins = $derived(
    data.meta.pins.filter(
      (p) =>
        data.used.includes(p.id) ||
        all ||
        port === p.port ||
        (query && p.label.includes(query.toUpperCase())) ||
        (!port && !query && ports.slice(0, 4).includes(p.port) && p.index < 2),
    ),
  );
  const left = $derived(
    pins.filter((p) => data.left.includes(p.id) || (!data.used.includes(p.id) && p.index % 2 === 0)),
  );
  const right = $derived(pins.filter((p) => !left.includes(p)));
  $effect(() => {
    pins;
    tick().then(() => update(id));
  });
  const af = (p: PinMeta) =>
    p.af.map((a) => 'AF' + a.af + ' ' + a.component.toUpperCase() + '_' + a.signal.toUpperCase()).join(' · ');
  $effect(() => {
    const pin = hover;
    if (!pin || !cx.generation()) return;
    let active = true;
    const read = () =>
      cx
        .inspect({ kind: 'pin_levels', pins: [pin] })
        .then((r) => {
          if (active) level = r[pin] === 'floating' ? 'Z' : r[pin].toUpperCase();
        })
        .catch(() => {});
    read();
    const t = setInterval(read, 150);
    return () => {
      active = false;
      clearInterval(t);
    };
  });
</script>

<div class="module mcu">
  <header>
    <span class="status-dot"></span><strong>{$tr('MICROCONTROLLER')}</strong><small>
      {data.meta.dynamic ? $tr('PACK') : 'MCU'}
    </small>
  </header>
  <h3>{data.meta.dynamic && isEsp32S3Board(data.meta) ? data.meta.name : data.meta.mcu}</h3>
  <div class="chip-sub">
    {#if isEsp32S3Board(data.meta)}Xtensa LX7 · {data.meta.flash_size / 1048576} {$tr('MB flash ·')} {data.meta
        .psram_size
        ? data.meta.psram_size / 1048576 +
          ' MB ' +
          data.meta.psram_profile?.split('-')[0].toUpperCase() +
          ' PSRAM'
        : $tr('No PSRAM')}{:else}ARM Cortex-{(data.meta.extends ?? data.meta.id) === 'stm32f429zi' ? 'M4' : 'M33'} ·
      {data.meta.flash_size / 1048576} {$tr('MB flash')}{/if}
  </div>
  <div class="pin-tools nodrag">
    <input aria-label="{$tr('Pin search')}" placeholder="{$tr('Find a pin…')}" bind:value={query} /><button
      onclick={() => (all = !all)}
    >
      {all ? $tr('All pins') : $tr('Active + selected ports')}
    </button>
  </div>
  <div class="ports nodrag">
    {#each ports as p}<button
        class:active={port === p}
        onclick={() => {
          port = port === p ? '' : p;
          all = false;
        }}
      >
        {p === 'GPIO' ? p : 'P' + p}
      </button>{/each}
  </div>
  <div class="pin-cols">
    {#each [left, right] as col, i}<div>
        {#each col as p (p.id)}<div
            role="group"
            class="terminal"
            class:right={i === 1}
            class:wired={data.used.includes(p.id)}
            data-pin={p.label}
            oncontextmenu={(event) => cx.pinMenu(p.id, event)}
            title={p.label + ' · ' + (hover === p.id ? level : '') + ' · ' + (af(p) || 'GPIO')}
            onpointerenter={() => {
              level = '';
              hover = p.id;
            }}
            onpointerleave={() => (hover = '')}
          >
            <Handle type="source" position={i ? Position.Right : Position.Left} id={p.id} />{p.label}
          </div>{/each}
      </div>{/each}
  </div>
  <footer>
    {hover ? data.meta.pins.find((p) => p.id === hover)?.label + ' · ' + level : $tr('GPIO MATRIX')}
    <span>{pins.length}/{data.meta.pins.length} {$tr('pins')}</span>
  </footer>
</div>
