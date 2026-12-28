<script lang="ts">
  import { translate as tr } from '../../workbench-ui/src/locale';
  import { onDestroy } from 'svelte';
  import { download } from '@boardecho/workbench-ui';
  import type { Run } from './review.worker';
  import type { Draft } from './experiment';

  import type { ExperimentStep } from '@boardecho/protocol';
  import type { BrowserWorkerHost } from './hosts';
  let { read, host }: { read: (replace: boolean) => Draft; host: BrowserWorkerHost } = $props();
  let dialog: HTMLDialogElement;
  let modules = $state.raw<File[]>([]);
  let worker = $state.raw<Worker>(),
    timer: number | undefined;
  let busy = $state(false),
    error = $state(''),
    file = $state<File>(),
    image = $state<File>();
  let response = $state.raw<{ run: Run; previous?: string; backend?: string }>();
  const run = $derived(response?.run),
    result = $derived(run?.result);
  const hex = (n: number) => '0x' + n.toString(16).padStart(8, '0').toUpperCase();
  function stop(message = '') {
    window.clearTimeout(timer);
    worker?.terminate();
    worker = undefined;
    busy = false;
    error = message;
  }
  onDestroy(() => stop());
  function discard() {
    stop();
    response = undefined;
  }
  let pin = $state(''),
    edges = $state('');
  async function capture() {
    if (busy) return;
    discard();
    busy = true;
    try {
      const draft = read(true),
        point = host.lastState;
      if (
        !point ||
        point.state !== 'Paused' ||
        !draft.source ||
        !draft.active ||
        !['stm32f429zi', 'stm32u585ci', 'stm32h563zi'].includes(draft.circuit.target) ||
        'boot_mode' in draft.active ||
        draft.active.format === 'bin'
      )
        throw Error('Pause a built-in STM32 target with an ELF or HEX image first.');
      const doc = draft.circuit;
      const trace = await host.exportTranscript();
      const wiring = await host.validateBoard(doc.target, doc.board);
      if (
        !wiring.ok ||
        trace.target !== doc.target ||
        trace.firmware_sha256 !== draft.source.sha256 ||
        JSON.stringify(trace.board) !== JSON.stringify(wiring.merged_board)
      )
        throw Error('Apply the wiring and record again with this image.');
      if (
        !trace ||
        trace.recipe_sha256 ||
        !trace.inputs.length ||
        trace.inputs.at(-1)!.position >= point.position ||
        host.lastState?.generation !== point.generation ||
        host.lastState?.position !== point.position
      )
        throw Error('Record inputs and advance past the final input before pausing.');
      const steps: ExperimentStep[] = [];
      for (const { position, event } of trace.inputs) {
        if (event.kind === 'part' && event.action === 'custom') {
          steps.push(
            { op: 'at', position },
            { op: 'input', input: { kind: 'part_input', part: event.part, ...event.value } },
          );
          continue;
        }
        if (event.kind !== 'part' || (event.action !== 'press' && event.action !== 'set'))
          throw Error('Only buttons, switches and part controls can be converted. No inputs skipped.');
        steps.push(
          { op: 'at', position },
          {
            op: 'input',
            input: {
              kind: event.action === 'press' ? 'press' : 'switch',
              part: event.part,
              value: event.value,
            },
          },
        );
      }
      const check = {
        op: 'edges',
        pin: pin.trim(),
        from: trace.inputs[0].position,
        equals: edges.trim() ? edges.split(',').map((e) => e.trim()) : [],
      };
      const plan = {
        version: 1,
        target: trace.target,
        board: doc.board,
        steps: [...steps, { op: 'at', position: point.position }, check],
        firmwareSha256: trace.firmware_sha256,
        partSha256: Object.keys(trace.part_modules ?? {}).length
          ? Object.values(trace.part_modules!).sort()
          : undefined,
      };
      if (dialog?.open && busy) start(JSON.stringify(plan), draft.source.bytes.slice().buffer);
    } catch (e) {
      stop(String(e));
    }
  }
  function start(text: string, firmware: File | ArrayBuffer) {
    const active = new Worker(new URL('./review.worker.ts', import.meta.url), { type: 'module' });
    worker = active;
    active.onmessage = ({ data }) => {
      if (worker !== active) return;
      if (!data.error) response = data;
      stop(data.error);
    };
    active.onerror = (event) => {
      if (worker === active) stop(event.message || 'Worker failed.');
    };
    timer = window.setTimeout(() => {
      if (worker === active) stop('Timed out. No result recorded.');
    }, 90000);
    active.postMessage({ base: new URL('kernel/', document.baseURI).href, text, firmware, modules });
  }
  async function execute() {
    if (!file || !image || busy) return;
    discard();
    busy = true;
    try {
      if (file.size > 24 * 1024 * 1024 || image.size > 16 * 1024 * 1024)
        throw Error('File too large: 24 MiB for reports, 16 MiB for firmware.');
      const text = await file.text();
      if (dialog?.open && busy) start(text, image);
    } catch (e) {
      stop(String(e));
    }
  }
</script>

<button onclick={() => dialog.showModal()}>{$tr('Review case')}</button>
<dialog
  aria-label="{$tr('Review case')}"
  bind:this={dialog}
  oncancel={(e) => {
    if (busy) e.preventDefault();
  }}
  onclose={() => {
    discard();
    file = image = undefined;
    modules = [];
    dialog?.querySelector('form')?.reset();
  }}
>
  <header><b>{$tr('Review case')}</b><button disabled={busy} onclick={() => dialog.close()}>{$tr('Close')}</button></header>
  <p>{$tr('Automation v1 · Re-run from reset in a separate WASM instance.')}</p>
  <form
    onsubmit={(e) => {
      e.preventDefault();
      void execute();
    }}
  >
    <label>
      {$tr('Case or report')}<input
        type="file"
        accept=".json"
        disabled={busy}
        onchange={(e) => {
          discard();
          file = e.currentTarget.files?.[0];
        }}
      />
    </label>
    <label>
      {$tr('Case firmware')}<input
        type="file"
        disabled={busy}
        onchange={(e) => {
          discard();
          image = e.currentTarget.files?.[0];
        }}
      />
    </label>
    <label>
      {$tr('External parts (optional)')}<input
        type="file"
        multiple
        accept=".wasm"
        disabled={busy}
        onchange={(e) => {
          discard();
          modules = Array.from(e.currentTarget.files ?? []);
        }}
      />
    </label>
    {#if busy}<button type="button" disabled={!worker} onclick={() => stop('Cancelled. No result recorded.')}>
        {$tr('Cancel run')}
      </button>
    {:else}<button class="primary" disabled={!file || !image}>{$tr('Run case')}</button>{/if}
  </form>
  <details>
    <summary>{$tr('Use this board’s recorded buttons or switches')}</summary>
    <p>
      {$tr('STM32 ELF / HEX · pause after the last input. Check transitions since the first input. Leave levels blank for no transitions. Re-runs from the original image.')}
    </p>
    <footer>
      <label>
        {$tr('Output pin')}<input bind:value={pin} disabled={busy} oninput={discard} placeholder="gpiob.0" />
      </label>
      <label>
        {$tr('Expected levels')}<input bind:value={edges} disabled={busy} oninput={discard} placeholder="high,low" />
      </label>
      <button disabled={busy || !pin.trim()} onclick={capture}>{$tr('From paused board')}</button>
    </footer>
  </details>
  {#if error}<p role="alert">{error}</p>{/if}
  {#if run && result}
    <section>
      <header>
        <strong class:bad={!!result.failure}>
          {result.failure ? `Failed · step ${result.failure.step}` : $tr('Passed')}
        </strong><span>{run.plan.target} · {result.events.length} {$tr('events')}</span>
      </header>
      {#if result.failure}<p>@ {result.failure.position} · {result.failure.message}</p>{/if}
      {#if result.fault}<p>
          {result.fault.symbol} · PC {hex(result.fault.registers.pc)} · SP {hex(result.fault.registers.sp)} · CFSR
          {hex(result.fault.cfsr)}
        </p>{/if}
      {#if response?.previous}<p class:bad={response.previous !== run.digest}>
          {response.backend} → wasm · {response.previous === run.digest
            ? $tr('Evidence matches')
            : $tr('Evidence differs')}
        </p>{:else}<p>{$tr('New baseline · no prior report')}</p>{/if}
      <code>{$tr('Evidence SHA-256 ·')} {run.digest}</code>
      {#each result.initial.filter((e) => e.kind === 'pin') as pinState}
        {@const events = result.events.filter((e) => e.kind === 'pin' && e.channel === pinState.channel)}
        {@const end = result.failure?.position ?? result.steps.at(-1)?.position ?? 0}
        <div>
          <code>
            {pinState.channel} · {pinState.value} → {events.at(-1)?.value ?? pinState.value} · {events.length} {$tr('changes')}
          </code>
          {#if events.length <= 1024 && end > 0}
            <svg
              width="100%"
              height="24"
              viewBox="0 0 600 24"
              preserveAspectRatio="none"
              aria-label={pinState.channel + ' by position'}
            >
              {#each [pinState, ...events] as e, i}
                {@const x = (e.position * 600) / end}
                {@const y = e.value === 'high' ? 3 : e.value === 'low' ? 21 : 12}
                {@const next = events[i]}
                <path
                  d={`M${x},${y} H${next ? (next.position * 600) / end : 600}${next ? ' V' + (next.value === 'high' ? 3 : next.value === 'low' ? 21 : 12) : ''}`}
                  fill="none"
                  stroke={e.value === 'conflict' ? '#ff9966' : e.value === 'floating' ? '#9ba6b0' : '#5fe4bd'}
                  stroke-width="1.6"
                  vector-effect="non-scaling-stroke"
                />
              {/each}
            </svg>
          {/if}
        </div>
      {/each}
    </section>
    <details open>
      <summary>{$tr('Checks & inputs')}</summary>
      <div class="scroll">
        {#each run.plan.steps as step, i}<div class:bad={i + 1 === result.failure?.step}>
            <b>{i + 1}. {step.op}</b> <code>{JSON.stringify(step)}</code> → {result.steps[i]
              ? JSON.stringify(result.steps[i].actual)
              : i + 1 === result.failure?.step
                ? $tr('stopped')
                : $tr('not run')}
          </div>{/each}
      </div>
    </details>
    <details>
      <summary>{$tr('GPIO & UART · first 200 events')}</summary>
      <div class="scroll">
        {#each result.events.slice(0, 200) as e}<code>
            @{e.position} · {e.channel} · {e.kind} → {e.value}
          </code><br />{/each}
      </div>
    </details>
    {#if result.fault}<details>
        <summary>{$tr('First fault')}</summary>
        <pre>{JSON.stringify(result.fault, null, 2)}</pre>
      </details>{/if}
    <details>
      <summary>{$tr('Wiring & identity')}</summary>
      <pre>{JSON.stringify(
          {
            firmware: run.plan.firmwareSha256,
            engine: run.engine,
            board: result.transcript?.board ?? run.plan.board ?? 'Reference board',
          },
          null,
          2,
        )}</pre>
    </details>
    <p>
      {$tr('Check inputs and assertions before sharing. Reports can also expose serial data, memory and register values.')}
    </p>
    <footer>
      <button onclick={() => download('case.json', run.plan)}>{$tr('Save case')}</button><button
        onclick={() => download('report.json', run)}
      >
        {$tr('Save report')}
      </button>
      {#if result.transcript}<button onclick={() => download('transcript.json', result.transcript)}>
          {$tr('Save input replay')}
        </button>{/if}
    </footer>
  {/if}
</dialog>

<style>
  dialog {
    width: min(760px, 94vw);
    max-height: 90dvh;
    overflow: auto;
    overflow-wrap: anywhere;
    padding: 20px;
    background: var(--panel);
    border: 1px solid #465c64;
    border-radius: 12px;
    color: var(--ink);
    font-size: 14px;
    line-height: 1.55;
    white-space: normal;
    text-align: left;
  }
  dialog::backdrop {
    background: #050e15bb;
  }
  header,
  form,
  footer {
    display: flex;
    align-items: center;
    gap: 12px;
    flex-wrap: wrap;
  }
  header {
    justify-content: space-between;
    font-size: 17px;
  }
  form {
    align-items: flex-end;
  }
  label {
    flex: 1;
    min-width: min(210px, 100%);
  }
  input {
    display: block;
    width: 100%;
    margin-top: 6px;
  }
  p,
  code,
  span {
    color: var(--muted);
    font-size: 13px;
  }
  section {
    margin: 14px 0;
    padding: 12px;
    background: #0d1c24;
    border-radius: 8px;
  }
  strong {
    color: #5fe4bd;
  }
  .bad,
  [role='alert'] {
    color: #ffad90;
  }
  summary {
    cursor: pointer;
    padding: 6px 0;
  }
  .scroll,
  pre {
    max-height: 170px;
    overflow: auto;
    white-space: pre-wrap;
  }
  .scroll div {
    border-top: 1px solid #32434b;
    padding: 4px 0;
  }
  button {
    max-width: 100%;
  }
</style>
