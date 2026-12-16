<script lang="ts">
  import { translate as tr } from '../locale';
  import { isEsp32S3Board, type PluginContext, type SerialStatus } from '@boardecho/protocol';
  import { address, portWarnings, routing } from './monitor';
  let { ctx }: { ctx: PluginContext } = $props();
  const host = $derived(ctx.host);
  const meta = $derived(ctx.view().meta);
  const s3 = $derived(isEsp32S3Board(meta));
  const onerror = $derived(ctx.error);
  import { tick } from 'svelte';
  const uart = $derived(ctx.view().uart);
  const onclear = $derived(ctx.view().clear);
  let component = $state('usart1'),
    timing = $state<'frame' | 'burst'>('frame'),
    ending = $state('LF'),
    sending = $state(false),
    raw = $state(false),
    input = $state(''),
    out = $state<HTMLPreElement>();
  const channels = $derived([
    ...(meta.family === 'esp32s3' && !meta.uarts.includes('usb_serial') ? ['usb_serial'] : []),
    ...meta.uarts,
    ...[...new Set(uart.map((c) => c.component))].filter(
      (c) => !meta.uarts.includes(c) && (meta.family !== 'esp32s3' || c !== 'usb_serial'),
    ),
  ]);
  $effect(() => {
    if (!channels.includes(component)) component = channels[0] ?? '';
  });
  const bytes = $derived(uart.filter((c) => c.component === component));
  const snapshot = $derived(ctx.view().snapshot);
  const generation = $derived(snapshot?.generation);
  const active = $derived(ctx.view().tab === 'UART' && !s3 && !!snapshot);
  const running = $derived(snapshot?.state === 'Running');
  // A paused input can change an RX register without advancing the position.
  const stoppedSnapshot = $derived(running ? undefined : snapshot);
  let status = $state.raw<SerialStatus>();
  let issue = $state('');
  const current = $derived(status?.generation === generation ? status : undefined);
  const port = $derived(current?.ports.find((p) => p.component === component));
  const warnings = $derived(port ? portWarnings(port) : []);
  const other = $derived(
    channels.filter(
      (name) =>
        name !== component &&
        (current?.ports.some((p) => p.component === name && p.tx > 0) ||
          uart.some((c) => c.component === name && c.hex.length)),
    ),
  );
  $effect(() => {
    const id = generation,
      poll = running;
    stoppedSnapshot;
    issue = '';
    if (!active || id === undefined) {
      status = undefined;
      return;
    }
    let live = true,
      timer: ReturnType<typeof setTimeout> | undefined;
    async function refresh(gen: number) {
      if (!live || ctx.signal.aborted) return;
      try {
        const result = await host.inspect({ kind: 'uart_status', generation: gen });
        if (!live || ctx.signal.aborted || result.generation !== generation) return;
        status = result;
        // Only the refresh cadence uses wall time. All rates and counts come from the core.
        if (poll) timer = setTimeout(() => void refresh(gen), 250);
      } catch (e) {
        if (live && !ctx.signal.aborted) {
          status = undefined;
          issue = String(e);
        }
      }
    }
    void refresh(id);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  });
  $effect(() => {
    bytes;
    tick().then(() => {
      if (out) out.scrollTop = out.scrollHeight;
    });
  });
  async function send() {
    if (sending || generation === undefined) return;
    const id = generation,
      payload = input,
      channel = component;
    const suffix = ending === 'CRLF' ? '\r\n' : ending === 'CR' ? '\r' : ending === 'LF' ? '\n' : '';
    sending = true;
    try {
      if (timing === 'frame' && port?.rx_frame_cycles === undefined)
        throw Error('Frame timing unavailable. Check the selected port and kernel version.');
      await host.sendInput({
        kind: 'uart_rx',
        component,
        generation: id,
        timing,
        ...(raw ? { hex: payload.replace(/\s/g, '') } : { text: payload + suffix }),
      });
      if (!ctx.signal.aborted && generation === id && component === channel && input === payload) input = '';
    } catch (e) {
      if (!ctx.signal.aborted && generation === id) onerror(e);
    } finally {
      sending = false;
    }
  }
</script>

{#if ctx.view().tab === 'UART'}
  <div class="dock-line">
    <strong>{$tr('Serial terminal')}</strong><select aria-label="{$tr('UART instance')}" bind:value={component}>
      {#each channels as u}<option>{u}</option>{/each}
    </select><button onclick={() => (raw = !raw)}>{raw ? $tr('Hex') : 'ASCII'}</button><button
      onclick={() => onclear('UART')}
    >
      {$tr('Clear')}
    </button>
    {#if !s3}
      <select aria-label="{$tr('UART timing')}" bind:value={timing}>
        <option value="frame">{$tr('Frame paced')}</option>
        <option value="burst">{$tr('Burst · same instant')}</option>
      </select>
      {#if !raw}
        <select aria-label="{$tr('Line ending')}" bind:value={ending}>
          {#each ['LF', 'CR', 'CRLF', 'None'] as option}<option value={option}>{$tr(option)}</option>{/each}
        </select>
      {/if}
      {#if timing === 'burst'}<small class="problem">{$tr('Simultaneous bytes can overrun RX.')}</small>
      {:else if port?.rx_frame_cycles}<small>{port.rx_frame_cycles} {$tr('cycles/frame')}</small>{/if}
    {/if}
    {#each other as name}
      <button class="activity" aria-label={'Show ' + name + ' output'} onclick={() => (component = name)}>
        {$tr('TX ·')} {name.toUpperCase()} ↗
      </button>
    {/each}
  </div>
  <section data-testid="uart-status" aria-label="{$tr('Serial monitor')}">
    {#if s3}
      {component === 'usb_serial' ? 'USB Serial/JTAG' : component} {$tr('· read only ·')} {bytes.reduce(
        (sum, c) => sum + c.hex.length / 2,
        0,
      )} {$tr('B in console')}
    {:else if port && current}
      <div class="summary">
        <b>{port.model}</b>
        <span>
          {!port.clock
            ? $tr('Clock off')
            : !port.enabled
              ? $tr('Disabled')
              : `${port.baud ?? '—'} baud · ${port.format ?? '—'}`}
        </span>
        <span>TX {port.tx} · RX {port.rx}</span>
        <span>
          {port.te && port.enabled && port.clock ? $tr('TX enabled') : $tr('TX off')} · {port.re &&
          port.enabled &&
          port.clock
            ? $tr('RX enabled')
            : $tr('RX off')}
        </span>
        {#if port.routes === null}<span>{$tr('Byte model · pin routing unavailable')}</span>
        {:else}
          <span>TX {$tr(routing(port, 'TX'))}</span>
          <span>RX {$tr(routing(port, 'RX'))}</span>
        {/if}
        <details>
          <summary>{$tr('Registers')}</summary>
          {current.clock_hz} {$tr('Hz core · BRR')} {address(port.brr)} · {#if port.routes === null}PRESC {port.presc} ·
          {/if}CR1 {address(port.cr1)} · CR2 {address(port.cr2)} · CR3 {address(port.cr3)} · SR/ISR {address(
            port.status,
          )} {$tr('· position')} {current.position}
        </details>
      </div>
      {#if warnings.length}<div class="problem">{warnings.join(' · ')}</div>{/if}
      <small>
        {$tr('Internal monitor · RX injects bytes, not pin edges. Counts since peripheral reset. Baud from modeled bit period.')}
      </small>
    {:else if issue}{$tr('Monitor unavailable:')} {issue}
    {:else if !active}{$tr('Internal byte monitor · route details unavailable')}
    {:else}{$tr('Reading peripheral configuration…')}{/if}
  </section>
  <pre class="console" bind:this={out} data-testid="uart">{bytes
      .map((c) => (raw ? c.hex.match(/../g)?.join(' ') : c.text))
      .join(raw ? ' ' : '') || $tr('Waiting for serial output…')}</pre>
  {#if !s3}<form
      onsubmit={(e) => {
        e.preventDefault();
        send();
      }}
    >
      <span class="prompt">›</span><input
        aria-label="{$tr('UART RX')}"
        placeholder={raw ? $tr('Hex bytes, e.g. 48 69') : $tr('Send UTF-8 text')}
        bind:value={input}
      /><button disabled={sending || generation === undefined}>{$tr('Send ↵')}</button>
    </form>{/if}
{/if}

<style>
  section {
    font-size: 12px;
    color: var(--muted);
    overflow-wrap: anywhere;
  }
  .summary {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 16px;
    align-items: baseline;
    color: var(--ink);
  }
  .summary b,
  .activity {
    color: var(--accent);
  }
  .problem {
    color: #ffba85;
  }
  summary {
    cursor: pointer;
    color: var(--muted);
  }
  details {
    font-family: var(--mono);
    min-width: 0;
  }
</style>
