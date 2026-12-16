<script lang="ts">
  import { translate as tr } from './locale';
  import { onMount, untrack } from 'svelte';
  import type { BoardPart, PartSchema, Scalar } from '@boardecho/protocol';
  import Telemetry from './Telemetry.svelte';
  import GeneratorPreview from './GeneratorPreview.svelte';
  import { defaults, localError, panelLayout, partSummary, type Params } from './part-config';
  import { names } from './circuit';
  import PixelLayout from './PixelLayout.svelte';
  let {
    part,
    schema,
    checkId,
    validate,
    apply,
    close,
  }: {
    part: BoardPart;
    schema: PartSchema;
    checkId: (id: string) => string;
    validate: (id: string, p: Params) => Promise<void>;
    apply: (id: string, p: Params, save: boolean) => Promise<void>;
    close: () => void;
  } = $props();
  let dialog: HTMLDialogElement;
  let id = $state(untrack(() => part.id));
  let p = $state<Params>(untrack(() => ({ ...defaults(schema), ...part.params })));
  let pending = $state(true),
    busy = $state(false),
    kernelError = $state(''),
    actionError = $state('');
  let pressed = $state(false),
    signalHigh = $state(true);
  let previewControls = $state<Params>({});
  const kind = $derived(schema.type);
  const geometry = $derived(panelLayout(p));
  const clientError = $derived(checkId(id) || localError(schema, p));
  const banner = $derived(clientError || actionError || kernelError);
  const groups = $derived.by(() => {
    const sections = new Map<string, [string, PartSchema['params'][string]][]>();
    for (const [k, v] of Object.entries(schema.params)) {
      const group = v.group ?? 'Parameters';
      if (!sections.has(group)) sections.set(group, []);
      sections.get(group)!.push([k, v]);
    }
    const order = ['Layout', 'Offset & Orientation', 'Color & Timing', 'Electrical'];
    const rank = (s: string) => (order.includes(s) ? order.indexOf(s) : order.length);
    return [...sections].sort(([a], [b]) => rank(a) - rank(b));
  });
  onMount(() => {
    dialog.showModal();
    return () => dialog.close();
  });
  $effect(() => {
    const values = $state.snapshot(p),
      nextId = id;
    kernelError = '';
    actionError = '';
    if (clientError) {
      pending = false;
      return;
    }
    pending = true;
    let current = true;
    const timer = setTimeout(async () => {
      try {
        await validate(nextId, values);
      } catch (e) {
        if (current) kernelError = (e as Error).message;
      } finally {
        if (current) pending = false;
      }
    }, 150);
    return () => {
      current = false;
      clearTimeout(timer);
    };
  });
  async function submit(save: boolean) {
    if (busy || pending || clientError || kernelError) return;
    busy = true;
    actionError = '';
    try {
      await apply(id, $state.snapshot(p), save);
      close();
    } catch (e) {
      actionError = (e as Error).message;
    } finally {
      busy = false;
    }
  }
  function update(key: string, value: Scalar) {
    p = { ...p, [key]: value };
  }
</script>

<dialog
  bind:this={dialog}
  aria-labelledby="config-title"
  oncancel={(e) => {
    e.preventDefault();
    if (!busy) close();
  }}
>
  <header>
    <div>
      <div class="kicker">{$tr('Circuit editor / Parameters')}</div>
      <h2 id="config-title">
        {$tr(schema.display_name ?? names[kind] ?? kind)} {$tr('configuration')} <span class="badge">{kind}</span>
      </h2>
    </div>
    <button class="dismiss" aria-label="{$tr('Close configuration')}" disabled={busy} onclick={close}>×</button>
  </header>
  <div class="body">
    <fieldset disabled={busy} class="identity">
      <label for="config-id">{$tr('Part ID')} {part.locked ? $tr('· 🔒 Locked') : ''}</label>
      <input id="config-id" bind:value={id} disabled={part.locked} spellcheck="false" />
    </fieldset>
    {#if schema.presets?.length}
      <fieldset disabled={busy} class="preset-bar">
        <legend>{$tr('Hardware presets')}</legend>
        {#each schema.presets as preset}
          <button
            class:chosen={Object.entries(preset.params).every(([k, v]) => p[k] === v)}
            onclick={() => (p = { ...p, ...preset.params })}
          >
            {$tr(preset.name)}
          </button>
        {/each}
      </fieldset>
    {/if}
    <div class="columns">
      <fieldset disabled={busy} class="fields">
        {#each groups as [group, fields]}
          <section>
            <h3>{$tr(group)}</h3>
            {#each fields as [key, field]}
              <div class="field-row">
                <div>
                  <label for={'cfg-' + key}>{$tr(field.label ?? key)}</label>
                  {#if field.description}<small id={'hint-' + key}>{$tr(field.description)}</small>{/if}
                </div>
                <div class="control">
                  {#if field.options}
                    {#if key === 'color'}<i class="swatch" style:background={String(p[key])}></i>{/if}
                    <select
                      id={'cfg-' + key}
                      aria-describedby={'hint-' + key}
                      value={p[key]}
                      onchange={(e) => update(key, e.currentTarget.value)}
                    >
                      {#each field.options as option}<option value={option}>{$tr(option)}</option>{/each}
                    </select>
                  {:else if field.type === 'boolean'}
                    <input
                      class="toggle"
                      type="checkbox"
                      id={'cfg-' + key}
                      aria-describedby={'hint-' + key}
                      checked={!!p[key]}
                      onchange={(e) => update(key, e.currentTarget.checked)}
                    />
                  {:else}
                    <input
                      id={'cfg-' + key}
                      aria-describedby={'hint-' + key}
                      type={field.type === 'integer' ? 'number' : 'text'}
                      min={field.min}
                      max={field.max}
                      step={field.step}
                      value={p[key]}
                      oninput={(e) =>
                        update(
                          key,
                          field.type === 'integer' && e.currentTarget.value !== ''
                            ? e.currentTarget.valueAsNumber
                            : e.currentTarget.value,
                        )}
                    />
                  {/if}
                </div>
              </div>
            {/each}
          </section>
        {/each}
      </fieldset>
      <aside class="preview">
        <div class="preview-head">
          <span class="kicker">{$tr('Hardware preview')}</span><span class="live">{$tr('● Live')}</span>
        </div>
        {#if kind === 'signal_generator'}
          <h3>{$tr('Output · two periods')}</h3>
          <GeneratorPreview params={p} />
          <p>
            {$tr('Connect OUT to an ADC pin. Set DC voltage with the offset. Save, then restart the board to apply.')}
          </p>
        {:else if schema.widget === 'telemetry'}
          <h3>{$tr(schema.display_name ?? kind)}</h3>
          <p>
            {schema.presets?.find((x) => Object.entries(x.params).every(([k, v]) => p[k] === v))?.name ??
              $tr('Custom configuration')}
          </p>
          <Telemetry
            values={{ ...p, ...previewControls }}
            controls={schema.controls}
            send={(key, value) => (previewControls = { ...previewControls, [key]: value })}
          />
        {:else if kind === 'ws2812'}
          <h3>{p.cols ? $tr('Matrix wiring') : $tr('Strip wiring')}</h3>
          <span class="badge">{String(p.color_order).toUpperCase()}</span>
          <div class="diagram"><PixelLayout params={p} /></div>
          <p>{partSummary(kind, p)}</p>
        {:else if kind === 'st7789'}
          <h3>{$tr('Display window')}</h3>
          <span class="badge">GRAM · {geometry.cols} × {geometry.rows}</span>
          <div class="diagram">
            <svg
              viewBox={'-8 -8 ' + (geometry.cols + 16) + ' ' + (geometry.rows + 16)}
              role="img"
              aria-label="{$tr('Controller GRAM with active viewport')}"
            >
              <defs>
                <pattern id="gram-grid" width="16" height="16" patternUnits="userSpaceOnUse">
                  <path d="M16 0 H0 V16" fill="none" stroke="#394a54" stroke-width="1" />
                </pattern>
              </defs>
              <rect width={geometry.cols} height={geometry.rows} fill="url(#gram-grid)" stroke="#81929b" />
              <rect
                data-testid="gram-viewport"
                x={geometry.x}
                y={geometry.y}
                width={Math.max(0, geometry.width) || 0}
                height={Math.max(0, geometry.height) || 0}
                fill="#5ed2a34d"
                stroke="#9be5be"
                stroke-width="2"
              />
            </svg>
          </div>
          <p>{geometry.width} × {geometry.height} {$tr('· origin (')}{geometry.x}, {geometry.y})</p>
          <div class="chips">
            {#each [['mirror_x', 'MIRROR X'], ['mirror_y', 'MIRROR Y'], ['bgr_panel', 'BGR'], ['ips', 'IPS']] as [key, label]}<span
                class:enabled={!!p[key]}
              >
                {label}
              </span>{/each}
          </div>
        {:else if ['button', 'switch', 'led'].includes(kind)}
          <h3>{$tr('Electrical response')}</h3>
          <div class="physical-preview">
            {#if kind === 'led'}<wokwi-led color={String(p.color)} value={signalHigh !== !!p.active_low}
              ></wokwi-led>
            {:else if kind === 'switch'}<wokwi-slide-switch value={p.initial ? 1 : 0}></wokwi-slide-switch>
            {:else}<button
                onclick={() => (pressed = !pressed)}
                aria-pressed={pressed}
                aria-label="{$tr('Preview button press')}"
              >
                <wokwi-pushbutton color="blue" {pressed}></wokwi-pushbutton>
              </button>{/if}
          </div>
          {#if kind === 'led'}
            <button aria-pressed={signalHigh} onclick={() => (signalHigh = !signalHigh)}>
              {$tr('Test input:')} {signalHigh ? $tr('HIGH') : $tr('LOW')}
            </button>
          {:else}
            <span class="badge">
              OUT · {(kind === 'button' ? pressed : p.initial)
                ? p.active_low
                  ? $tr('LOW')
                  : $tr('HIGH')
                : $tr('High impedance')}
            </span>
          {/if}
          <p>
            {$tr('Active')} {p.active_low ? $tr('LOW') : $tr('HIGH')} · {kind === 'led'
              ? p.color
              : kind === 'switch'
                ? p.initial
                  ? $tr('initially ON')
                  : $tr('initially OFF')
                : p.bounce_ns + ' ns bounce'}
          </p>
        {:else}
          <h3>{$tr(schema.display_name ?? names[kind] ?? kind)}</h3>
          <p>{schema.pins.map((pin) => pin.name).join(' · ')}</p>
        {/if}
      </aside>
    </div>
  </div>
  {#if banner}<div class="error-banner" role="alert">{banner}</div>{/if}
  <footer>
    <button disabled={busy} onclick={() => (p = defaults(schema))}>{$tr('Reset defaults')}</button>
    <span class="validation" aria-live="polite">
      {busy ? $tr('Applying…') : pending ? $tr('Validating…') : banner ? '' : $tr('✓ Valid configuration')}
    </span>
    <button disabled={busy} onclick={close}>{$tr('Cancel')}</button>
    <button disabled={!!clientError || !!kernelError || busy || pending} onclick={() => submit(false)}>
      {$tr('Apply')}
    </button>
    <button
      class="primary"
      disabled={!!clientError || !!kernelError || busy || pending}
      onclick={() => submit(true)}
    >
      {$tr('Apply & Save')}
    </button>
  </footer>
</dialog>

<style>
  dialog {
    width: min(820px, calc(100vw - 24px));
    max-height: calc(100dvh - 32px);
    padding: 0;
    border: 1px solid #46565e;
    border-radius: 9px;
    background: #0d1319;
    color: #e5efee;
    box-shadow: 0 24px 100px #000b;
  }
  dialog[open] {
    display: flex;
    flex-direction: column;
  }
  dialog::backdrop {
    background: #050a10b8;
  }
  header,
  footer,
  .identity,
  .preview-head,
  .control,
  .chips,
  .preset-bar {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  header,
  footer {
    padding: 16px 22px;
    background: #131b23;
    flex: none;
  }
  header {
    justify-content: space-between;
    border-bottom: 1px solid #35444d;
  }
  .kicker,
  legend,
  section h3 {
    font: 600 10px var(--mono);
    letter-spacing: 0.11em;
    text-transform: uppercase;
    color: #92bcb3;
  }
  h2 {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 10px;
    font-size: 21px;
    margin: 5px 0 0;
    letter-spacing: -0.03em;
  }
  .badge,
  .chips span {
    font: 10px var(--mono);
    border: 1px solid #43575b;
    color: #abc6c5;
    border-radius: 3px;
    padding: 3px 6px;
    letter-spacing: 0.04em;
  }
  .dismiss {
    font-size: 21px;
    padding: 0 8px;
  }
  .body {
    padding: 16px 22px;
    overflow-y: auto;
  }
  fieldset {
    margin: 0;
    padding: 0;
    min-width: 0;
    border: 0;
  }
  .identity {
    margin-bottom: 15px;
  }
  .identity label {
    color: #bfd1d3;
    font-size: 12px;
  }
  input:not(.toggle),
  select {
    font-family: var(--mono);
    background: #101820;
  }
  .preset-bar {
    flex-wrap: wrap;
    padding: 9px 0 15px;
  }
  .preset-bar legend {
    padding: 0;
  }
  .preset-bar button {
    font: 11px var(--mono);
    padding: 5px 7px;
  }
  .preset-bar button.chosen {
    color: #bbf0d7;
    border-color: #629a80;
    background: #1a352d;
  }
  .columns {
    display: grid;
    grid-template-columns: minmax(0, 1.3fr) minmax(0, 1fr);
    gap: 18px;
    align-items: start;
  }
  .fields section,
  .preview {
    border: 1px solid #32414a;
    border-radius: 5px;
    background: #131b23;
  }
  .fields section + section {
    margin-top: 8px;
  }
  .fields h3 {
    margin: 0;
    padding: 9px 12px;
    border-bottom: 1px solid #2e3b43;
  }
  .field-row {
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 8px 12px;
    gap: 8px;
  }
  .field-row + .field-row {
    border-top: 1px solid #223039;
  }
  .field-row label {
    font-size: 13px;
    font-weight: 600;
  }
  .field-row small {
    display: block;
    color: #a6b6bd;
    font-size: 11px;
    line-height: 1.35;
    margin-top: 2px;
  }
  .control input:not(.toggle),
  .control select {
    width: 80px;
  }
  .swatch {
    width: 12px;
    height: 12px;
    border: 1px solid #aebac1;
    border-radius: 50%;
  }
  .toggle {
    appearance: none;
    cursor: pointer;
    width: 30px;
    height: 17px;
    border-radius: 20px;
    border: 1px solid #5b6d75;
    background: #233039;
    position: relative;
  }
  .toggle:before {
    content: '';
    position: absolute;
    top: 2px;
    left: 2px;
    width: 11px;
    height: 11px;
    border-radius: 50%;
    background: #c0cccf;
  }
  .toggle:checked {
    background: #2c6250;
    border-color: #75b699;
  }
  .toggle:checked:before {
    left: 15px;
    background: #c8f5d6;
  }
  .preview {
    padding: 16px;
    position: sticky;
    top: 0;
    background: #101920;
  }
  .preview-head {
    justify-content: space-between;
  }
  .live {
    font: 10px var(--mono);
    color: #9ce3b9;
  }
  .preview h3 {
    font-size: 17px;
    margin: 18px 0 6px;
  }
  .diagram,
  .physical-preview {
    padding: 16px 10px;
    margin: 16px 0 10px;
    border-block: 1px solid #2e4048;
    background: #0d151b;
  }
  svg {
    display: block;
    margin: auto;
    width: 100%;
    height: 180px;
  }
  .preview p {
    font: 12px/1.6 var(--mono);
    color: #c6d6d5;
    margin: 8px 0;
  }
  .chips {
    flex-wrap: wrap;
  }
  .chips span {
    color: #8e9da5;
  }
  .chips .enabled {
    color: #b7f4ce;
    border-color: #527e68;
    background: #20372c;
  }
  .physical-preview {
    text-align: center;
    padding: 30px 0;
  }
  .error-banner {
    color: #ffb6a4;
    background: #30201f;
    padding: 8px 22px;
    font-size: 13px;
  }
  footer {
    flex-wrap: wrap;
    border-top: 1px solid #35444d;
  }
  .validation {
    flex: 1;
    font: 10px var(--mono);
    color: #a1c9ad;
  }
  @media (max-width: 650px) {
    .columns {
      grid-template-columns: 1fr;
    }
    .preview {
      position: static;
    }
    header,
    footer,
    .body {
      padding: 12px;
    }
    .validation {
      display: none;
    }
    footer {
      justify-content: space-between;
    }
  }
</style>
