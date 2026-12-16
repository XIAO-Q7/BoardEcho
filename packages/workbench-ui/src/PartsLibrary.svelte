<script lang="ts">
  import { translate as tr } from './locale';
  import type { PartSchema } from '@boardecho/protocol';
  import { names } from './circuit';
  import HardwareStatus from './HardwareStatus.svelte';
  let { catalog, add }: { catalog: PartSchema[]; add: (type: string) => void } = $props();
  const descriptions: Record<string, [string, string, string]> = {
    led: ['Displays', 'Indicator light', '灯 发光二极管'],
    button: ['Inputs', 'Momentary push button', '按键 按钮'],
    switch: ['Inputs', 'Latching slide switch', '开关 拨动'],
    signal_generator: [
      'Inputs',
      'Analog voltage · ADC',
      '信号发生器 模拟 电压 偏置 相位 频率 正弦 方波 三角 锯齿 waveform dc sine square',
    ],
    ws2812: ['Displays', 'Addressable RGB strip or matrix', '灯带 点阵'],
    st7789: ['Displays', 'SPI color LCD panel', '屏 彩屏 显示'],
    lcd1602: ['Displays', 'I²C · 0x27 · 16 × 2 characters', 'lcd1602 字符屏 液晶 显示 1602 i2c 插件'],
    bme280: [
      'Sensors',
      'I²C · 0x76 · Temperature, pressure, humidity',
      '温湿度 温度 湿度 气压 传感器 i2c 插件',
    ],
    mpu9250: ['Sensors', 'I²C motion sensor · IMU', 'i2c 姿态 加速度 陀螺仪 传感器'],
    lan8742a: ['Network', 'RMII Ethernet PHY', '以太网 网口'],
  };
  let dialog: HTMLDialogElement, field: HTMLInputElement;
  let query = $state(''),
    category = $state('All');
  const items = $derived(
    catalog.map((p) => {
      const [group, summary, alias] =
        descriptions[p.type] ?? (p.dynamic ? ['Plugins', p.type, '插件'] : ['Other', p.type, '']);
      const title = p.type === 'lcd1602' ? 'LCD1602' : (p.display_name ?? names[p.type] ?? p.type);
      const pins = p.pins.map((x) => x.name).join('  ');
      return {
        p,
        group,
        summary,
        title,
        pins,
        search: [title, p.type, pins, summary, alias, group, $tr(title), $tr(summary), $tr(group)].join(' ').toLowerCase(),
      };
    }),
  );
  const results = $derived(
    items.filter(
      (i) =>
        (category === 'All' || category === i.group) &&
        query
          .toLowerCase()
          .trim()
          .split(/\s+/)
          .every((q) => i.search.includes(q)),
    ),
  );
  function clear() {
    query = '';
    category = 'All';
    field.focus();
  }
  function choose(type: string) {
    dialog.close();
    add(type);
  }
  export function open() {
    dialog.showModal();
    clear();
  }
</script>

<dialog bind:this={dialog} aria-label="{$tr('Parts library')}">
  <header>
    <div>
      <div class="eyebrow">{$tr('Circuit canvas')}</div>
      <h2>{$tr('Parts library')}</h2>
    </div>
    <button aria-label="{$tr('Close parts library')}" onclick={() => dialog.close()}>×</button>
  </header>
  <input
    type="search"
    aria-label="{$tr('Search parts')}"
    placeholder="{$tr('Search name, function or pin…')}"
    bind:this={field}
    bind:value={query}
    onkeydown={(e) => {
      if (e.key === 'Enter' && !e.isComposing && results.length === 1) choose(results[0].p.type);
    }}
  />
  <nav aria-label="{$tr('Part category')}">
    {#each ['All', ...new Set(items.map((i) => i.group))] as g}<button
        aria-pressed={category === g}
        onclick={() => (category = g)}
      >
        {$tr(g)}
      </button>{/each}
  </nav>
  <div class="catalog">
    {#each results as item (item.p.type)}
      {@const type = item.p.type}
      <button class="tile" aria-label={$tr('Add') + ' ' + $tr(item.title)} onclick={() => choose(type)}>
        <svg
          aria-hidden="true"
          viewBox="0 0 80 56"
          fill="none"
          stroke="#95bec8"
          stroke-width="2"
          stroke-linecap="round"
          stroke-linejoin="round"
        >
          {#if type === 'signal_generator'}
            <rect x="4" y="5" width="72" height="46" rx="5" fill="#102931" />
            <path d="M10 28H70M40 11V45" stroke="#315961" />
            <path d="M10 28Q17 0 25 28T40 28T55 28T70 28" stroke="#76efd2" />
          {:else if type === 'led'}
            <path d="M35 37v15m10-15v10" /><path
              d="M26 34v-13a14 14 0 0 1 28 0v13h3v4H23v-4z"
              fill="#287862"
              stroke="#bcf69e"
            /><path d="M32 24v-3q0-7 7-8" stroke="#dcffcf" stroke-width="3" />
          {:else if type === 'switch'}
            <path d="M23 39v10m17-10v10m17-10v10" /><rect
              x="11"
              y="15"
              width="58"
              height="25"
              rx="4"
              fill="#2d4652"
            /><rect x="18" y="21" width="44" height="13" rx="2" fill="#0d181d" /><rect
              x="40"
              y="19"
              width="19"
              height="17"
              rx="2"
              fill="#bce898"
              stroke="#def7c2"
            />
          {:else if type === 'button'}
            <path d="M9 17h62M9 39h62" /><rect
              x="17"
              y="6"
              width="46"
              height="44"
              rx="6"
              fill="#445967"
            /><circle cx="40" cy="28" r="15" fill="#2377a1" stroke="#7edbff" /><path
              d="M31 24q2-6 9-6"
              stroke="#d5f4ff"
            />
          {:else if type === 'lcd1602'}
            <rect x="5" y="8" width="70" height="40" rx="4" fill="#215247" />
            <rect x="11" y="15" width="58" height="26" rx="2" fill="#bcd990" />
            <path d="M16 23h45M16 32h31" stroke="#304022" stroke-dasharray="2 3" stroke-width="5" />
          {:else if type === 'st7789'}
            <rect x="9" y="5" width="62" height="45" rx="4" fill="#1d514c" /><rect
              x="15"
              y="10"
              width="50"
              height="31"
              rx="2"
              fill="#10191f"
            /><path d="M20 27h9v-9h9v14h9v-8h12" stroke="#bcf69e" />
            {#each item.p.pins as _, i}<circle
                cx={25 + 6 * i}
                cy="46"
                r="1.5"
                fill="#ecc373"
                stroke="none"
              />{/each}
          {:else if type === 'ws2812'}
            <rect x="6" y="5" width="68" height="46" rx="4" fill="#152127" />
            {#each Array(15) as _, i}<rect
                x={12 + (i % 5) * 12}
                y={11 + Math.floor(i / 5) * 13}
                width="8"
                height="8"
                rx="2"
                stroke="none"
                fill={['#addfa0', '#63cbde', '#bc9def', '#f3ba75'][(i + Math.floor(i / 5)) % 4]}
              />{/each}
          {:else if type === 'mpu9250'}
            <rect x="12" y="7" width="56" height="42" rx="4" fill="#19497a" /><rect
              x="22"
              y="18"
              width="21"
              height="21"
              rx="2"
              fill="#18242b"
            /><path d="M54 15v19l8-4m-8 4l-6-5" stroke="#bcf69e" />
          {:else}
            {#each Array(5) as _, i}<path d={`M12 ${12 + 8 * i}h56`} />{/each}
            <rect x="20" y="5" width="40" height="46" rx="5" fill="#254048" /><path
              d="M32 28h16m-8-8v16"
              stroke="#bcf69e"
            />
          {/if}
        </svg>
        <span>
          <strong>{$tr(item.title)}</strong><HardwareStatus {type} /><span>{$tr(item.summary)}</span><small>
            {item.pins || $tr('No terminals')}
          </small>
        </span>
      </button>
    {:else}<div class="empty">
        <p>{$tr('No matching parts')}</p>
        <button onclick={clear}>{$tr('Clear filters')}</button>
      </div>{/each}
  </div>
  <footer>{results.length} / {items.length} {$tr('parts · Choose a part to add it to the draft.')}</footer>
</dialog>

<style>
  dialog {
    width: min(760px, 94vw);
    max-height: 90dvh;
    color: var(--ink);
    background: #172329;
    padding: 20px;
    border: 1px solid #455e64;
    border-radius: 12px;
    box-shadow: 0 24px 90px #0008;
  }
  dialog::backdrop {
    background: #040d14b8;
  }
  header,
  nav {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }
  header {
    justify-content: space-between;
    margin-bottom: 14px;
  }
  h2 {
    font-size: 22px;
    margin: 3px 0 0;
  }
  header button {
    font-size: 18px;
  }
  dialog input[type='search'] {
    width: 100%;
    padding: 10px 12px;
    background: #0e1b22;
    font-size: 14px;
  }
  nav {
    padding: 14px 0;
  }
  nav button[aria-pressed='true'] {
    background: #284436;
    border-color: #76aa77;
    color: var(--accent);
  }
  .catalog {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 10px;
  }
  dialog .tile {
    display: flex;
    align-items: center;
    text-align: left;
    gap: 12px;
    min-height: 98px;
    padding: 12px;
    border-radius: 8px;
    background: #1c2b34;
    overflow-wrap: anywhere;
  }
  .tile svg {
    flex: 0 0 74px;
    width: 74px;
  }
  .tile span {
    display: grid;
    gap: 5px;
    min-width: 0;
    color: #c3d6dc;
  }
  .tile strong {
    font-size: 15px;
    color: var(--ink);
  }
  .tile small {
    font: 11.5px/1.5 var(--mono);
    color: #90c4c1;
    word-spacing: 4px;
  }
  .empty {
    grid-column: 1/-1;
    text-align: center;
    padding: 16px;
  }
  footer {
    font-size: 12px;
    color: var(--muted);
    margin-top: 14px;
  }
  @media (max-width: 660px) {
    .catalog {
      grid-template-columns: 1fr;
    }
    dialog {
      padding: 14px;
    }
    .tile svg {
      flex-basis: 58px;
      width: 58px;
    }
  }
</style>
