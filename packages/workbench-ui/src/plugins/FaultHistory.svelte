<script lang="ts">
  import { translate as tr } from '../locale';
  import type { FaultHistory } from '@boardecho/protocol';
  import { address, faultReason, faultTitle } from './monitor';
  let { history }: { history: FaultHistory } = $props();
  let selected = $state(0);
  const f = $derived(history.events.find((x) => x.sequence === selected) ?? history.events[0]);
</script>

{#if f}
  <section class="fault" data-testid="fault-history" aria-label="{$tr('Cortex-M fault history')}">
    <header>
      <b>{faultTitle(f)}</b>
      <strong>{f.symbol}</strong>
      {#if f.source}<code>{f.source.file}:{f.source.line}</code>{:else}<small>{$tr('No line info')}</small>{/if}
      <small>{(f.seconds * 1000).toFixed(4)} {$tr('ms · position')} {f.position}</small>
      <select
        aria-label="{$tr('Fault history')}"
        value={f.sequence}
        onchange={(e) => (selected = Number(e.currentTarget.value))}
      >
        {#each history.events as item (item.sequence)}
          <option value={item.sequence}>
            #{item.sequence} · {faultTitle(item)} · {address(item.registers.pc)}
          </option>
        {/each}
      </select>
    </header>
    {#if history.dropped}<p>
        {$tr('First and latest records retained ·')} {history.dropped} {$tr('omitted.')} {history.total} {$tr('total.')}
      </p>{/if}
    <p>{faultReason(f)}</p>
    <div class="values">
      <span>PC <code>{address(f.registers.pc)}</code></span>
      <span>SP <code>{address(f.registers.sp)}</code></span>
      <span>LR <code>{address(f.registers.lr)}</code></span>
      {#if f.mmfar !== null}<span>MMFAR <code>{address(f.mmfar)}</code></span>{/if}
      {#if f.bfar !== null}<span>BFAR <code>{address(f.bfar)}</code></span>{/if}
      <span>CFSR <code>{address(f.cfsr)}</code></span>
      <span>HFSR <code>{address(f.hfsr)}</code></span>
    </div>
    {#if f.mpu_interval}<small>
        {$tr('MPU interval')} {address(f.mpu_interval[0])}–{address(f.mpu_interval[1] - 1)} {$tr('· includes fault address')}
      </small>{/if}
    <details>
      <summary>{$tr('Registers before handler entry')}</summary>
      <div class="values">
        {#each Object.entries(f.registers) as [key, value]}<span>
            {key.toUpperCase()} <code>{address(value)}</code>
          </span>{/each}
      </div>
    </details>
  </section>
{/if}

<style>
  .fault {
    margin: 5px 0 8px;
    padding: 8px 12px;
    color: var(--ink);
    border: 1px solid #794e36;
    border-left: 3px solid #ffad78;
    background: #29231f;
    border-radius: 6px;
    font-size: 12px;
    overflow-wrap: anywhere;
  }
  header,
  .values {
    display: flex;
    flex-wrap: wrap;
    gap: 4px 14px;
    align-items: center;
  }
  b,
  p {
    color: #ffc097;
  }
  p {
    margin: 4px 0;
  }
  .values {
    color: #c8bcb3;
  }
  code {
    color: var(--ink);
  }
  select {
    margin-left: auto;
    min-width: 0;
    max-width: 100%;
    padding: 3px;
    font-size: 12px;
  }
  details {
    margin-top: 4px;
  }
  summary {
    cursor: pointer;
    color: var(--muted);
  }
</style>
