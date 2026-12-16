<script lang="ts">
  import { translate as tr } from './locale';
  import { Handle, Position } from '@xyflow/svelte';
  import { getContext } from 'svelte';
  import '@wokwi/elements/dist/esm/led-element.js';
  import '@wokwi/elements/dist/esm/pushbutton-element.js';
  import '@wokwi/elements/dist/esm/slide-switch-element.js';
  import PixelLayout from './PixelLayout.svelte';
  import { partSummary } from './part-config';
  import Telemetry from './Telemetry.svelte';
  import GeneratorPreview from './GeneratorPreview.svelte';
  import Imu3dWidget from './Imu3dWidget.svelte';
  import type { BoardPart, PartSchema } from '@boardecho/protocol';
  import { names, type CanvasContext } from './circuit';
  import DisplayCanvas from './DisplayCanvas.svelte';
  let {
    id,
    data,
  }: {
    id: string;
    data: { part: BoardPart; schema?: PartSchema; pins: string[]; left: boolean; configurable: boolean };
  } = $props();
  const cx = getContext<CanvasContext>('tb-circuit');
  const v = $derived(cx.live(id));
  const kind = $derived(data.part.type!);
  const widget = $derived(
    data.schema?.widget ??
      (
        {
          led: 'indicator',
          button: 'button',
          switch: 'switch',
          ws2812: 'pixel_matrix',
          st7789: 'framebuffer',
          mpu9250: 'imu3d',
        } as Record<string, string>
      )[kind],
  );
  const params = $derived(data.part.params ?? {});
  const binding = $derived(cx.binding(id));
  function down(e: PointerEvent) {
    if (e.button !== 0) return;
    e.stopPropagation();
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    cx.buttons.down('pointer:' + e.pointerId, id);
  }
  function release(e: PointerEvent) {
    cx.buttons.up('pointer:' + e.pointerId);
  }
</script>

<div
  class="module part"
  role="group"
  aria-label={id}
  ondblclickcapture={(e) => {
    if (!data.configurable || (e.target as Element).closest('button')) return;
    e.stopPropagation();
    e.preventDefault();
    cx.configure(id);
  }}
  data-part={id}
  data-on={v.on === true ? '1' : '0'}
  class:lit={kind === 'led' && !!v.on}
>
  <header>
    <strong>{id.toUpperCase()}</strong><span>
      {$tr(data.schema?.display_name ?? names[kind] ?? kind)}
    </span>{#if data.schema?.dynamic}<small class="plugin-badge">
        {$tr('PLUGIN')}
      </small>{/if}{#if data.part.locked}<small> {$tr('Locked')} </small>{/if}
    {#if data.configurable}<button
        class="nodrag gear"
        aria-label={$tr('Configure') + ' ' + id}
        title={$tr('Configure') + ' ' + id}
        onclick={(e) => {
          e.stopPropagation();
          cx.configure(id);
        }}
      >
        ⚙
      </button>{/if}
  </header>
  <div class="part-body" class:reverse={data.left}>
    <div class="terminals">
      {#each data.pins as p}<div class="terminal">
          {p}<Handle type="source" position={data.left ? Position.Right : Position.Left} id={id + '.' + p} />
        </div>{/each}
    </div>
    <div class="device nodrag">
      {#if widget === 'imu3d'}<Imu3dWidget
          values={v}
          send={(key, value) => cx.input({ kind: 'part_input', part: id, key, value })}
        />
      {:else if kind === 'signal_generator'}
        <GeneratorPreview {params} />
      {:else if kind === 'lcd1602'}
        <div class="character-lcd" class:backlight={!!v.light} aria-label="{$tr('LCD1602 display')}">
          {#each [v.row1, v.row2] as row}<div>
              {String(row ?? '')
                .slice(0, 16)
                .padEnd(16)}
            </div>{/each}
        </div>
        <small>0x27 · {v.on ? $tr('Display on') : $tr('Display off')} · {v.writes ?? 0} {$tr('chars')}</small>
      {:else if widget === 'telemetry'}<Telemetry
          values={v}
          controls={data.schema?.controls}
          send={(key, value) => cx.input({ kind: 'part_input', part: id, key, value })}
        />
      {:else if widget === 'indicator'}<wokwi-led
          color={String(v.color ?? data.part.params?.color ?? 'red')}
          value={!!v.on}
        ></wokwi-led><small>{v.on ? $tr('HIGH') : $tr('OFF')} · {v.toggles ?? 0} {$tr('toggles')}</small>
      {:else if widget === 'button'}<button
          class="physical"
          aria-label={$tr('Hold') + ' ' + id}
          onpointerdown={down}
          onpointerup={release}
          onpointercancel={release}
          onlostpointercapture={release}
          onblur={() => {
            cx.buttons.up('focus: ');
            cx.buttons.up('focus:Enter');
          }}
          onkeydown={(e) => {
            if ([' ', 'Enter'].includes(e.key)) {
              e.preventDefault();
              if (!e.repeat) cx.buttons.down('focus:' + e.key, id);
            }
          }}
          onkeyup={(e) => {
            if ([' ', 'Enter'].includes(e.key)) {
              e.preventDefault();
              cx.buttons.up('focus:' + e.key);
            }
          }}
        >
          <wokwi-pushbutton color="blue" pressed={!!v.pressed}></wokwi-pushbutton>
        </button><small>
          {#if kind === 'button'}<button
              class="binding"
              aria-label={$tr('Bind key for') + ' ' + id}
              title="{$tr('Choose a keyboard shortcut')}"
              onclick={(e) => {
                e.stopPropagation();
                cx.selectButton(id);
              }}
            >
              {#if binding}<kbd>{binding}</kbd>{:else}{$tr('Bind key')}{/if}
            </button>{:else}{$tr('Hold')}{/if} · {v.presses ?? 0} {$tr('presses')}
        </small>
      {:else if widget === 'switch'}<button
          class="physical"
          aria-label={$tr('Toggle') + ' ' + id}
          onclick={() => cx.input({ kind: 'switch', part: id, value: !v.on })}
        >
          <wokwi-slide-switch value={v.on ? 1 : 0}></wokwi-slide-switch>
        </button><small>{v.on ? $tr('ON') : $tr('OFF')} · {v.flips ?? 0} {$tr('flips')}</small>
      {:else if widget === 'pixel_matrix'}
        <PixelLayout {params} rgb={typeof v.rgb === 'string' ? v.rgb : undefined} compact />
        <small class="part-summary">{partSummary(kind, params)}</small><small>{v.frames ?? 0} {$tr('frames')}</small>
      {:else if widget === 'framebuffer'}<DisplayCanvas frame={cx.frame(id)} />
        <small class="part-summary">{partSummary(kind, params)}</small><small>{v.pixels ?? 0} px</small>
      {:else if kind === 'lan8742a'}<b class="chipmark">PHY</b><small>{v.rmii ?? 'RMII'}</small>
      {:else}<b class="chipmark">{$tr(data.schema?.display_name ?? names[kind] ?? kind)}</b>{/if}
    </div>
  </div>
</div>

<style>
  .character-lcd {
    font: bold 16px/1.35 monospace;
    letter-spacing: 1.5px;
    white-space: pre;
    color: #182d22;
    background: #778864;
    border: 5px solid #182921;
    border-radius: 5px;
    padding: 5px 9px;
    margin: 3px 0 6px;
    box-shadow:
      inset 0 1px 5px #132c2470,
      0 0 0 2px #487669;
  }
  .character-lcd.backlight {
    background: #c4ec88;
  }
  .device .binding {
    color: var(--accent);
    font: inherit;
    padding: 0 4px;
    border-radius: 4px;
    min-height: 0;
    line-height: 14px;
  }
  .binding kbd {
    font-size: 12px;
  }
  .plugin-badge {
    color: #86e5cd;
    letter-spacing: 0.08em;
    font-size: 8px;
    border: 1px solid #37746d;
    border-radius: 3px;
    padding: 2px 4px;
  }
</style>
