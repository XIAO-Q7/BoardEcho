<script lang="ts">
  import { translate as tr } from './locale';
  import type { WorkbenchHost, InspectSymbols, InspectRegisters, InspectPeek } from '@boardecho/protocol';
  import { hex } from './circuit';
  let { host, onerror }: { host: WorkbenchHost; onerror: (e: unknown) => void } = $props();
  let regs: InspectRegisters | undefined = $state(),
    symbols: InspectSymbols = $state([]),
    breaks: number[] = $state([]),
    query = $state(''),
    address = $state(''),
    watch = $state('0x40020010'),
    watches: string[] = $state([]),
    values: InspectPeek = $state([]);
  let alive = true;
  async function refresh() {
    try {
      const [r, b, v] = await Promise.all([
        host.inspect({ kind: 'registers' }),
        host.breakpoint({ action: 'list' }),
        host.inspect({ kind: 'peek', addresses: watches.map((addr) => ({ addr })) }),
      ]);
      if (alive) {
        regs = r;
        breaks = b.breakpoints;
        values = v;
      }
    } catch (e) {
      onerror(e);
    }
  }
  $effect(() => {
    alive = true;
    let pending = false;
    const poll = async () => {
      if (!pending) {
        pending = true;
        await refresh();
        pending = false;
      }
    };
    poll();
    const t = setInterval(poll, 400);
    return () => {
      alive = false;
      clearInterval(t);
    };
  });
  $effect(() => {
    let active = true;
    host
      .inspect({ kind: 'symbols', query, limit: 24 })
      .then((r) => {
        if (active) symbols = r;
      })
      .catch(onerror);
    return () => {
      active = false;
    };
  });
  async function toggle(addr: number) {
    try {
      const x = (addr >>> 0) & ~1;
      breaks = (await host.breakpoint({ action: breaks.includes(x) ? 'remove' : 'add', addr: x }))
        .breakpoints;
    } catch (e) {
      onerror(e);
    }
  }
  async function addWatch() {
    try {
      await host.inspect({ kind: 'peek', addresses: [{ addr: watch }] });
      if (!watches.includes(watch)) watches = [...watches, watch];
      await refresh();
    } catch (e) {
      onerror(e);
    }
  }
</script>

<div class="debug-grid">
  <section>
    <h4>{$tr('CPU registers')}</h4>
    <div class="registers">
      {#each Object.entries(regs ?? {})
        .filter(([n]) => !['r13', 'r14', 'r15'].includes(n))
        .sort(([a], [b]) => a.localeCompare(b, undefined, { numeric: true })) as [name, v]}<div>
          {name}<code>{hex(v)}</code>
        </div>{/each}
    </div>
  </section>
  <section>
    <h4>{$tr('Software breakpoints')}</h4>
    <input
      placeholder="{$tr('Search ELF symbols')}"
      aria-label="{$tr('Search ELF symbols')}"
      bind:value={query}
    />{#each symbols as s}<button class="symbol" onclick={() => toggle(s.addr)}>
        {breaks.includes(s.addr & ~1) ? '●' : '○'}
        {s.name} <code>{hex(s.addr & ~1)}</code>
      </button>{/each}
    <form
      onsubmit={(e) => {
        e.preventDefault();
        if (/^0x[\da-f]+$/i.test(address)) toggle(Number(address));
        else onerror(Error('Enter a hexadecimal address'));
      }}
    >
      <input aria-label="{$tr('Breakpoint address')}" placeholder="0x0800…" bind:value={address} /><button>
        {$tr('Toggle')}
      </button>
    </form>
    {#each breaks as a}<button onclick={() => toggle(a)}>× {hex(a)}</button>{/each}
  </section>
  <section>
    <h4>{$tr('Peripheral watch')}</h4>
    <small>{$tr('Peek never clears read-to-clear flags.')}</small>
    <form
      onsubmit={(e) => {
        e.preventDefault();
        addWatch();
      }}
    >
      <input aria-label="{$tr('Peripheral address')}" bind:value={watch} /><button>{$tr('Watch')}</button>
    </form>
    {#each values as v, i}<div>
        <code>{hex(v.addr)} → {hex(v.value)}</code>
        <button
          onclick={() => {
            watches = watches.filter((_, j) => j !== i);
            refresh();
          }}
        >
          ×
        </button>
      </div>{/each}
  </section>
</div>
