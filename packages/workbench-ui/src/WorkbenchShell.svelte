<script lang="ts">
  import Language from './Language.svelte';
  import { translate as tr } from './locale';
  import { onMount, untrack } from 'svelte';
  import type {
    WorkbenchHost,
    HostCapabilities,
    StateSnapshot,
    Frame,
    BoardMeta,
    Board,
    Layout,
    DescribeResponse,
    Target,
    CircuitDocument,
    TranscriptBundle,
    Diagnostic,
    UartTxChunk,
    LoadResponse,
    Esp32S3Settings,
    SpeedTarget,
  } from '@boardecho/protocol';
  import { isEsp32S3Board } from '@boardecho/protocol';
  import CircuitCanvas from './CircuitCanvas.svelte';
  import Dock from './Dock.svelte';
  import { blank, download, hex, merged } from './circuit';
  import { checkFirmware, firmwareError } from './firmware';
  import { defaultSampleForTarget, findSample, samplesForTarget } from './samples';
  let {
    host,
    mode = 'web',
    onOpenBuildConfig,
    onSelectBoard,
    onLoadFirmware,
    onSetS3Setting,
    onStartDebug,
    readCircuit,
    setDemoScope,
    initialTarget = 'stm32f429zi',
    initialDemo,
    currentLoad,
    initialImage,
    initialCircuit,
    visible = true,
    sampleBase = 'samples/',
  }: {
    host: WorkbenchHost;
    mode?: 'web' | 'vscode';
    onSelectBoard?: (target: Target) => Promise<void>;
    onSetS3Setting?: <K extends keyof Esp32S3Settings>(key: K, value: Esp32S3Settings[K]) => Promise<void>;
    onLoadFirmware?: () => Promise<void>;
    onStartDebug?: () => Promise<void>;
    onOpenBuildConfig?: () => void;
    readCircuit?: (t: Target, demo?: string) => Promise<CircuitDocument | null> | CircuitDocument | null;
    setDemoScope?: (demo: string, switched: boolean) => void;
    initialTarget?: Target;
    initialDemo?: string;
    currentLoad?: LoadResponse;
    initialImage?: { bytes: Uint8Array; name: string; sample?: string; sha256: string };
    initialCircuit?: CircuitDocument;
    visible?: boolean;
    sampleBase?: string;
  } = $props();
  let desc: DescribeResponse | undefined = $state.raw(),
    target: Target = $state('stm32f429zi'),
    meta = $derived(desc?.boards.find((b) => b.id === target)),
    snapshot: StateSnapshot | undefined = $state.raw(),
    loadedImage: LoadResponse | undefined = $state.raw(),
    draftImage: LoadResponse | undefined = $state.raw(),
    confirmedAt = $state(0),
    caps: HostCapabilities | undefined = $state.raw(),
    frames: Record<string, Frame> = $state.raw({});
  const isS3 = $derived(isEsp32S3Board(meta ?? target));
  let hardware = $state(false),
    openeth = $state(false),
    flashProfile = $state('dev-nor-ro'),
    psramProfile = $state('none'),
    bootMode = $state<'ram_elf' | 'ram_download' | 'flash_boot'>('ram_download'),
    rom = $state<File>(),
    carrier = $state('');
  function defaults(t: Target) {
    const b = desc?.boards.find((b) => b.id === t);
    if (tab === 'Replay' && isEsp32S3Board(b ?? t)) tab = 'UART';
    hardware = false;
    openeth = b?.openeth ?? false;
    flashProfile = b?.flash_profile ?? 'dev-nor-ro';
    psramProfile = b?.psram_profile ?? 'none';
    bootMode = 'ram_download';
    rom = undefined;
    carrier = '';
  }
  let board: Board = $state(blank()),
    layout: Layout = $state({}),
    version = $state(0),
    pending = $state(false),
    error = $state(''),
    tab = $state('UART'),
    dockTabs = $state.raw<string[]>([]),
    pinActions = $state.raw<import('@boardecho/protocol').PinAction[]>([]),
    binAddr = $state('0x08000000'),
    sample = $state(''),
    firmware = $state(''),
    canvas = $state<CircuitCanvas>(),
    dock = $state<Dock>(),
    arming = $state(false),
    expanded = $state(false),
    uart: UartTxChunk[] = $state.raw([]),
    diagnostics: Diagnostic[] = $state.raw([]),
    clearAt = -1;
  let diagCache = new Map<string, Diagnostic>();
  const fail = (e: unknown) => {
    error = e instanceof Error ? e.message : String(e);
  };
  let switchDialog: HTMLDialogElement;
  // Never revert the current canvas speculatively: a fetch or save may fail.
  async function switchTo(action: () => Promise<void>) {
    if (blocked || switchDialog.open) return;
    error = '';
    const state = canvas?.switchState();
    if (state === 'busy') {
      error = 'Finish the current edit first.';
      return;
    }
    pending = true;
    try {
      if (state === 'confirm') {
        switchDialog.returnValue = 'cancel';
        const choice = await new Promise<string>((resolve) => {
          switchDialog.addEventListener('close', () => resolve(switchDialog.returnValue), { once: true });
          switchDialog.showModal();
        });
        if (choice === 'save') {
          if (!(await canvas?.save())) return;
        } else if (choice !== 'discard') return;
      }
      await action();
    } catch (e) {
      fail(e);
    } finally {
      pending = false;
    }
  }
  const targetSamples = $derived(meta?.dynamic ? [] : samplesForTarget(target));
  const activeSample = $derived(sample ? findSample(sample) : undefined);
  const guided = $derived(
    !!initialDemo &&
      initialDemo === sample &&
      (sample === 'f429-button-led-uart' || sample === 'f429-noop') &&
      board.use_reference_board !== false &&
      !board.parts.length &&
      !board.nets.length &&
      !draftImage,
  );
  function clear(k: string) {
    if (k === 'UART') uart = [];
    else {
      diagCache.clear();
      diagnostics = [];
      clearAt = snapshot?.position ?? -1;
    }
  }
  function clean() {
    uart = [];
    frames = {};
    diagCache.clear();
    diagnostics = [];
    clearAt = -1;
  }
  const SPEED_STOPS: SpeedTarget[] = [0.01, 0.05, 0.1, 0.25, 0.5, 1, 2, 5, 10, 'max'];
  let speedIndex = $state(SPEED_STOPS.length - 1);
  const targetSpeed = $derived(SPEED_STOPS[speedIndex]);
  function speedStopIndex(value: SpeedTarget | undefined) {
    if (value == null || value === 'max') return SPEED_STOPS.length - 1;
    let best = 0;
    let bestDiff = Infinity;
    for (let i = 0; i < SPEED_STOPS.length - 1; i++) {
      const d = Math.abs(Math.log(Number(SPEED_STOPS[i])) - Math.log(value));
      if (d < bestDiff) {
        best = i;
        bestDiff = d;
      }
    }
    return best;
  }
  function formatTargetSpeed(value: SpeedTarget) {
    return value === 'max' ? 'Max' : `${value}×`;
  }
  function formatActualSpeed(value: number | undefined, running: boolean) {
    if (!running) return '0×';
    if (value == null || !Number.isFinite(value) || value <= 0) return '…';
    if (value < 0.01) return '<0.01×';
    if (value < 10) return `${value.toFixed(2)}×`;
    if (value < 100) return `${value.toFixed(1)}×`;
    return `${Math.round(value)}×`;
  }
  function formatIps(value: number | undefined) {
    if (!value || !Number.isFinite(value) || value <= 0) return '';
    if (value >= 1_000_000) return `${(value / 1_000_000).toFixed(2)}M/s`;
    if (value >= 1_000) return `${(value / 1_000).toFixed(1)}k/s`;
    return `${Math.round(value)}/s`;
  }
  function update(s: StateSnapshot) {
    if (ready && !ownLoad && host.lastLoad && host.lastLoad.target !== target) return;
    loadedImage = host.lastLoad;
    confirmedAt = Date.now();
    if (s.generation !== snapshot?.generation || s.position < (snapshot?.position ?? 0)) clean();
    snapshot = s;
    if (s.target_speed !== undefined) speedIndex = speedStopIndex(s.target_speed);
    if (s.uart_tx.length) uart = [...uart, ...s.uart_tx].slice(-4096);
    const incoming = [...s.diagnostics, ...s.soft_warnings];
    for (const d of incoming) {
      if ((d.last_position ?? s.position) > clearAt) diagCache.set([d.kind, d.source, d.detail].join(':'), d);
    }
    if (incoming.length) diagnostics = [...diagCache.values()].slice(-500);
  }
  async function guarded(f: () => Promise<unknown>) {
    error = '';
    try {
      await f();
    } catch (e) {
      fail(e);
    }
  }
  async function restore(t: Target) {
    const doc = await readCircuit?.(t);
    board = { ...doc?.board, parts: doc?.board.parts ?? [], nets: doc?.board.nets ?? [] };
    layout = doc?.layout ?? {};
    version++;
  }
  function b64(bytes: Uint8Array) {
    let s = '';
    for (let i = 0; i < bytes.length; i += 16384) s += String.fromCharCode(...bytes.subarray(i, i + 16384));
    return btoa(s);
  }
  let source = untrack(() => initialImage);
  export function experimentDraft(replace = false) {
    if (blocked || !canvas || !ready || running)
      throw Error('Pause the board and finish any pending operation first.');
    if (replace && (canvas.hasUnsavedChanges() || snapshot?.wiring_pending))
      throw Error('Save or revert circuit edits and apply pending wiring before opening an experiment.');
    return {
      source: source?.sha256 === imageId ? source : undefined,
      circuit: canvas.draftDocument(),
      active,
      speed: targetSpeed,
    };
  }
  async function loadBytes(bytes: Uint8Array, name: string, boardOverride?: Board, builtin?: string) {
    const info = builtin ? findSample(builtin) : undefined;
    const destination = info?.target ?? target;
    const chip = desc?.boards.find((b) => b.id === destination);
    const s3 = isEsp32S3Board(chip ?? destination);
    const boot = info?.bootMode ?? bootMode;
    ownLoad = true;
    try {
      checkFirmware(bytes, name, s3, s3 && boot === 'flash_boot');
      const effectiveBoard = boardOverride ?? canvas?.draftDocument().board ?? board;
      const fromDraft = !boardOverride && JSON.stringify(effectiveBoard) !== JSON.stringify(board);
      if (s3) {
        const common = {
          target: destination,
          board: effectiveBoard,
          ...(chip?.dynamic && chip.execution_mode ? { execution_mode: chip.execution_mode } : {}),
          openeth: destination === target ? openeth : (chip?.openeth ?? false),
        };
        if (boot === 'flash_boot') {
          if (!rom) throw Error('Choose an ESP32-S3 boot ROM first.');
          await host.load({
            ...common,
            boot_mode: boot,
            rom: { base64: b64(new Uint8Array(await rom.arrayBuffer())) },
            flash: { base64: b64(bytes) },
            flash_profile: flashProfile,
            psram_profile: psramProfile,
          });
        } else await host.load({ ...common, boot_mode: boot, elf: { base64: b64(bytes) } });
      } else
        await host.load({
          target: destination,
          firmware_base64: b64(bytes),
          board: effectiveBoard,
          ...(/\.bin$/i.test(name) && binAddr ? { load_addr: binAddr } : {}),
        });
      if (destination !== target) {
        target = destination;
        defaults(target);
      }
      if (info?.bootMode) bootMode = info.bootMode;
      draftImage = fromDraft ? host.lastLoad : undefined;
      const actual = host.lastLoad;
      const sha256 = actual && ('boot_mode' in actual ? actual.elf_sha256 : actual.firmware_sha256);
      source =
        host.capabilities.mode === 'browser-worker' && sha256
          ? { bytes, name, sample: builtin, sha256 }
          : undefined;
      firmware = name;
      hardware = false;
    } catch (e) {
      throw firmwareError(name, destination, e);
    } finally {
      ownLoad = false;
    }
  }
  async function demo(name: string, workspace = false) {
    const info = findSample(name);
    if (!info) throw Error('Sample not found: ' + name);
    // The plain workbench can have an older, board-only save. Direct links and
    // explicit selections always prefer the requested demo's own circuit.
    const local = workspace && setDemoScope ? await readCircuit?.(info.target) : null;
    let doc = local ?? (setDemoScope ? await readCircuit?.(info.target, name) : null);
    if (!doc && info.hasCircuit) {
      const cr = await fetch(sampleBase + name + '.circuit.json');
      if (!cr.ok) throw Error('Sample circuit not found: ' + name);
      doc = (await cr.json()) as CircuitDocument;
    } else if (!setDemoScope && !info.hasCircuit) doc = await readCircuit?.(info.target);
    const nextBoard = { ...doc?.board, parts: doc?.board.parts ?? [], nets: doc?.board.nets ?? [] };
    const nextLayout = doc?.layout ?? (initialDemo === name && (name === 'f429-button-led-uart' || name === 'f429-noop')
      ? { b1: { x: -290, y: 225, key: 'KeyB' } } : {});
    const r = await fetch(sampleBase + name + '.elf');
    if (!r.ok) throw Error('Sample not found: ' + name);
    await loadBytes(new Uint8Array(await r.arrayBuffer()), name + '.elf', nextBoard, name);
    setDemoScope?.(local ? '' : name, ready);
    board = nextBoard;
    layout = nextLayout;
    carrier = '';
    version++;
    sample = name;
  }
  async function select(t: Target, requested?: string) {
    pending = true;
    try {
      await onSelectBoard?.(t);
      const linked = samplesForTarget(t).find((s) => s.id === requested);
      const def = !desc?.boards.find((b) => b.id === t)?.dynamic
        ? (linked ?? defaultSampleForTarget(t))
        : undefined;
      if (mode !== 'vscode' && def) await demo(def.id, !linked);
      else {
        target = t;
        defaults(t);
        await restore(t);
        setDemoScope?.('', ready);
        if (host.lastLoad?.target !== t) {
          snapshot = undefined;
          sample = '';
          firmware = '';
          clean();
        }
      }
      binAddr = desc?.boards.find((b) => b.id === t)?.default_load_addr ?? '0x08000000';
    } finally {
      pending = false;
    }
  }
  let ready = false,
    ownLoad = false;
  $effect(() => {
    const loaded = currentLoad;
    untrack(() => {
      if (ready && loaded && !ownLoad) {
        if (target !== loaded.target) {
          target = loaded.target;
          defaults(target);
          restore(target).catch(fail);
        }
        firmware = 'Workspace firmware';
        sample = '';
      }
    });
  });
  onMount(() => {
    const off = [
      host.onState(update),
      host.onFrame((f) => (frames = { ...frames, [f.part]: f })),
      host.onError(fail),
      host.onCapabilities((c) => (caps = c)),
    ];
    guarded(async () => {
      desc = await host.describe();
      if (currentLoad) {
        target = currentLoad.target;
        defaults(target);
        if (initialCircuit?.target === target) {
          board = initialCircuit.board;
          layout = initialCircuit.layout;
          version++;
        } else await restore(target);
        if (source?.sha256 !== imageId) source = undefined;
        firmware = source?.name ?? 'Workspace firmware';
        sample = source?.sample ?? '';

        if ('boot_mode' in currentLoad) {
          openeth = currentLoad.openeth ?? openeth;
          bootMode = currentLoad.boot_mode;
        } else binAddr = hex(currentLoad.load_addr);
      } else if (mode === 'vscode') {
        target = initialTarget;
        defaults(target);
        await restore(target);
      } else await select(initialTarget, initialDemo);
      ready = true;
    });
    return () => off.forEach((f) => f());
  });
  function replayed(b: TranscriptBundle) {
    draftImage = undefined;
    // Transcripts contain hardware, not layout. Retain local positions and keys
    // only for the same named parts of the same type, never take them from a trace.
    const current = canvas?.draftDocument();
    const previous = current && meta ? merged(meta, current.board).parts : [];
    const local = Object.fromEntries(
      Object.entries(current?.layout ?? {}).filter(
        ([id]) =>
          id === 'mcu' ||
          b.board.parts.some(
            (p) => p.id === id && previous.some((old) => old.id === id && old.type === p.type),
          ),
      ),
    );
    if (!b.board.parts.some((p) => p.locked === true)) {
      canvas?.importDraft({ ...b.board, use_reference_board: false }, local, true);
      return;
    }
    const ref = meta?.reference_board;
    const restored = {
      parts: b.board.parts.filter(
        (p) =>
          !p.locked ||
          JSON.stringify(p.params) !== JSON.stringify(ref?.parts.find((r) => r.id === p.id)?.params),
      ),
      nets: b.board.nets.filter(
        (n) => !ref?.nets.some((r) => JSON.stringify(r.pins) === JSON.stringify(n.pins)),
      ),
    };
    canvas?.importDraft(restored, local, true);
  }
  const disconnected = $derived(!!caps?.disconnected);
  const controlled = $derived(!!snapshot?.gdb_running || !!caps?.gdbAttached);
  const unavailable = $derived(disconnected || pending || controlled);
  const blocked = $derived(unavailable || arming);
  async function runLab() {
    if (!guided || blocked || !dock || !snapshot || snapshot.position !== 0 || snapshot.wiring_pending)
      return;
    const generation = snapshot.generation;
    arming = true;
    try {
      const stop = await dock.call('logic.capture', { generation, pins: ['gpioc.13', 'gpiob.0'] });
      if (typeof stop !== 'function') throw Error('Capture was not armed.');
      try {
        if (!guided || !dock || unavailable || generation !== snapshot?.generation || snapshot.wiring_pending)
          throw Error('Session changed.');
        await host.run();
      } catch (e) {
        await stop();
        throw e;
      }
    } finally {
      arming = false;
    }
  }
  const running = $derived(snapshot?.state === 'Running');
  // The ARM kernel can remain Ready after stepping from the reset vector.
  const resume = $derived(
    snapshot?.state === 'Paused' || (snapshot?.state === 'Ready' && snapshot.position > 0),
  );
  const active = $derived(loadedImage?.target === target && snapshot ? loadedImage : undefined);
  const imageId = $derived(
    active && ('boot_mode' in active ? (active.elf_sha256 ?? active.nor_sha256) : active.firmware_sha256),
  );
  async function reload() {
    ownLoad = true;
    pending = true;
    try {
      await host.reload();
    } finally {
      pending = false;
      ownLoad = false;
    }
  }
  const status = $derived(
    disconnected
      ? 'Disconnected'
      : controlled
        ? 'GDB controls execution'
        : typeof snapshot?.stop_reason === 'object' && snapshot.stop_reason?.kind === 'Breakpoint'
          ? 'Breakpoint'
          : (snapshot?.state ?? (meta?.dynamic || mode === 'vscode' ? 'No firmware' : 'Starting')),
  );
</script>

<div class="workbench" data-mode={mode} class:guided class:focused={guided && !expanded} inert={pending}>
  <dialog class="switch-circuit" bind:this={switchDialog} aria-labelledby="switch-title">
    <h2 id="switch-title">{$tr('Unsaved circuit changes')}</h2>
    <p>{$tr('Keep your changes before switching?')}</p>
    {#if setDemoScope}<p>{$tr('Saved in this browser. Firmware is not included.')}</p>{/if}
    <form method="dialog">
      <button value="cancel">{$tr('Cancel')}</button>
      <button value="discard">{$tr('Discard and switch')}</button>
      <button value="save" class="primary">{$tr('Save and switch')}</button>
    </form>
  </dialog>
  {#if mode === 'vscode'}<Language />{/if}
  <div class="control-row">
    {#if guided}
      <button class="lab-tools" aria-expanded={expanded} onclick={() => (expanded = !expanded)}>
        {expanded ? $tr('Focus lab') : $tr('All controls')}
      </button>
      {#if !expanded}<strong class="lab-title">STM32F429ZI</strong>{/if}
    {/if}
    <label class="field">
      <span>{$tr('Target board')}</span><select
        aria-label="{$tr('Target board')}"
        value={target}
        disabled={blocked}
        onchange={(e) => {
          const picker = e.currentTarget;
          const next = picker.value as Target;
          picker.value = target;
          void switchTo(() => select(next));
        }}
      >
        {#each desc?.boards ?? [] as b}<option value={b.id}>
            {b.name}{b.dynamic ? $tr('· PACK') : ''}
          </option>{/each}
      </select>
    </label>
    <label class="file-btn" title="{$tr('Import Chip Pack')}">
      + .chip.toml<input
        type="file"
        aria-label="{$tr('Import Chip Pack')}"
        accept=".toml"
        disabled={pending}
        onchange={(e) => {
          const file = e.currentTarget.files?.[0];
          e.currentTarget.value = '';
          if (!file) return;
          void switchTo(async () => {
            if (file.size > 262144) throw Error('Chip pack exceeds 256 KiB.');
            const r = await host.registerChip(await file.text(), file.name);
            desc = await host.describe();
            await select(r.board.id);
          });
        }}
      />
    </label>
    {#if isS3 && (mode === 'web' || (onSetS3Setting && caps?.esp32s3))}
      <button aria-expanded={hardware} disabled={blocked} onclick={() => (hardware = !hardware)}>
        {$tr('Hardware')}
      </button>
    {/if}
    {#if isS3 && mode === 'web' && hardware}
      <div class="board-options">
        <span class="eyebrow">{$tr('Next firmware load')}</span>
        <label class="field">
          <span>{$tr('Boot mode')}</span><select bind:value={bootMode}>
            <option value="ram_download">{$tr('RAM download · 40 MHz')}</option>
            <option value="ram_elf">{$tr('Direct RAM · 160 MHz')}</option><option value="flash_boot">
              {$tr('Flash boot')}
            </option>
          </select>
        </label>
        <label><input type="checkbox" bind:checked={openeth} /> open_eth</label>
        {#if bootMode === 'flash_boot'}
          <label class="field">
            <span>{$tr('Flash profile')}</span><select bind:value={flashProfile}>
              <option>dev-nor-ro</option><option>dev-nor-rw</option>
            </select>
          </label>
          <label class="field">
            <span>PSRAM</span><select bind:value={psramProfile}>
              {#each meta?.psram_profiles ?? [] as p}<option>{p}</option>{/each}
            </select>
          </label>
          <label class="file-btn">
            {$tr('Boot ROM')}<input type="file" accept=".bin" onchange={(e) => (rom = e.currentTarget.files?.[0])} />
          </label>
        {/if}
      </div>
    {/if}
    {#if mode === 'vscode'}
      {#if hardware && isS3 && onSetS3Setting && caps?.esp32s3}
        <label title="{$tr('Changing Ethernet reloads firmware.')}">
          <input
            type="checkbox"
            checked={caps.esp32s3.openeth}
            onchange={(e) => {
              const value = e.currentTarget.checked;
              e.currentTarget.checked = !value;
              guarded(() => onSetS3Setting!('openeth', value));
            }}
          /> open_eth
        </label>
      {/if}
      <button disabled={blocked} onclick={() => guarded(async () => onLoadFirmware?.())}>
        {$tr('Load firmware')}
      </button>
      <button onclick={() => guarded(async () => onStartDebug?.())}>
        {isS3 ? $tr('Start ESP32-S3 GDB') : $tr('Start Cortex-Debug')}
      </button>
    {:else}
      {#if targetSamples.length > 0}<label class="field">
          <span>{$tr('Built-in demo')}</span><select
            disabled={blocked || meta?.dynamic}
            aria-label="{$tr('Built-in demo')}"
            value={sample}
            onchange={(e) => {
              const next = e.currentTarget.value;
              e.currentTarget.value = sample;
              void switchTo(() => demo(next));
            }}
          >
            <option disabled value="">{$tr('Custom firmware')}</option>{#each targetSamples as item}<option
                value={item.id}
              >
                {$tr(item.label)}
              </option>{/each}
          </select>
        </label>{/if}
      <label class="file-btn firmware-file">
        {$tr('Open local firmware')}
        {#if setDemoScope}<small>{$tr('Runs locally. No upload.')}</small>{/if}
        <input aria-label={$tr('Open local firmware')}
          type="file"
          accept={isS3 ? (bootMode === 'flash_boot' ? '.bin' : '.elf') : '.elf,.hex,.bin'}
          disabled={blocked}
          onchange={(e) => {
            const f = e.currentTarget.files?.[0];
            e.currentTarget.value = '';
            if (f) {
              pending = true;
              guarded(async () => {
                await loadBytes(new Uint8Array(await f.arrayBuffer()), f.name);
                sample = '';
                setDemoScope?.('', true);
              }).finally(() => (pending = false));
            }
          }}
        />
      </label>
      {#if !isS3}<details class="bin">
          <summary>{$tr('BIN address')}</summary><input aria-label="{$tr('BIN load address')}" bind:value={binAddr} />
        </details>{/if}
    {/if}
    <span class="grow"></span>
    <div
      class="execution"
      class:lab-start={guided &&
        !expanded &&
        dock?.hasCommand('logic.capture') &&
        !running &&
        snapshot?.position === 0}
    >
      <button
        class="primary"
        disabled={!snapshot || blocked || running || !!snapshot.stop_evidence}
        onclick={() => guarded(() => (resume ? host.resume() : host.run()))}
      >
        {resume ? $tr('▶ Continue') : $tr('▶ Run')}
      </button>
      <button disabled={!running || blocked} onclick={() => guarded(() => host.pause())}>{$tr('Pause')}</button>
      <button
        disabled={!snapshot || running || blocked || !!snapshot.stop_evidence}
        onclick={() => guarded(() => host.step())}
      >
        {$tr('Step')}
      </button>
      {#if !isS3 || (loadedImage && 'boot_mode' in loadedImage && loadedImage.boot_mode === 'flash_boot')}<button
          disabled={!snapshot || blocked || (isS3 && running)}
          title="{$tr('Reset volatile state and keep committed Flash')}"
          onclick={() => guarded(() => host.reset())}
        >
          {$tr('Reset')}
        </button>{/if}
      <button
        disabled={!snapshot || blocked}
        title="{$tr('Reload the original firmware and wiring. Discards unsaved Flash changes.')}"
        onclick={() => guarded(reload)}
      >
        {snapshot?.wiring_pending ? $tr('Apply & reload') : $tr('Reload')}
      </button>
    </div>
  </div>
  <div class="telemetry">
    <b class="state-pill" class:running={status.includes('Running')}><i></i>{$tr(status)}</b><span>
      PC <code>{hex(snapshot?.pc)}</code>
    </span><span>{$tr('Executed')} <code data-testid="executed">{snapshot?.executed ?? 0}</code></span><span>
      {$tr('Virtual time')} <code data-testid="virtual-time">
        {((snapshot?.simulated_seconds ?? 0) * 1000).toFixed(3)} ms
      </code>
    </span>
    <div
      class="speed-control"
      title={snapshot?.ips
        ? `Target ${formatTargetSpeed(targetSpeed)} · Estimated actual ${formatActualSpeed(snapshot.actual_speed, status === 'Running')} (~${formatIps(snapshot.ips)})`
        : $tr('Target simulation speed and estimated actual speed')}
    >
      <label>
        <span>{$tr('Speed')}</span><input
          type="range"
          aria-label="{$tr('Target speed')}"
          disabled={!snapshot || blocked}
          min="0"
          max={SPEED_STOPS.length - 1}
          step="1"
          value={speedIndex}
          oninput={(e) => {
            speedIndex = e.currentTarget.valueAsNumber;
            guarded(() => host.setSpeed(SPEED_STOPS[speedIndex]));
          }}
        />
      </label><code class="speed-target" data-testid="target-speed">
        {formatTargetSpeed(targetSpeed)}
      </code><span class="speed-actual">
        {$tr('Actual')} <code data-testid="actual-speed">
          {disconnected || controlled ? '—' : formatActualSpeed(snapshot?.actual_speed, status === 'Running')}
        </code>
      </span>
    </div>
    <span class="grow"></span>
    {#if active && 'boot_mode' in active}<b>
        ESP32-S3 {active.boot_mode === 'ram_download'
          ? $tr('RAM download')
          : active.boot_mode === 'ram_elf'
            ? 'RAM ELF'
            : $tr('Flash boot')}
      </b>{/if}
    {#if carrier}<span>{carrier}</span>{/if}
    {#if active && 'openeth' in active && active.openeth}<b> {$tr('open_eth enabled')} </b>{/if}
    <small data-testid="loaded-image" title={imageId ? `Loaded SHA-256: ${imageId}` : undefined}>
      {firmware}{imageId ? ` · ${imageId.slice(0, 12)}` : ''}
    </small>{#if caps?.gdbServer}<code>
        GDB {caps.gdbEndpoint}
      </code>{/if}
  </div>
  {#if disconnected && confirmedAt}
    <div class="bench-notice" role="status">
      {$tr('Connection lost. Last confirmed at')} {new Date(confirmedAt).toLocaleTimeString()}{$tr('. Readings are frozen.')}
    </div>
  {:else if active && active === draftImage && !snapshot?.wiring_pending}
    <div class="bench-notice" role="status">
      {$tr('Loaded from an unsaved circuit. Export evidence captures the loaded wiring, not later edits.')}
    </div>
  {/if}
  {#if snapshot?.wiring_pending}
    <div class="bench-notice" data-testid="wiring-pending">
      {$tr('Saved wiring is pending. Live readings still use the previous wiring. Apply & reload starts over.')}
    </div>
  {/if}
  {#if snapshot?.fault_count && active}
    <div class="bench-notice" role="status" data-testid="fault-alert">
      {$tr('Cortex-M fault recorded ×')}{snapshot.fault_count} {$tr('· CPU state:')} {$tr(snapshot.state)}
      {#if dockTabs.includes('Diagnostics')}<button onclick={() => (tab = 'Diagnostics')}>
          {$tr('View faults')}
        </button>{/if}
    </div>
  {/if}
  {#if snapshot?.stop_evidence}
    <div class="bench-notice" role="status">
      {snapshot.stop_evidence.summary}{#if dockTabs.includes('Diagnostics')}<button
          onclick={() => (tab = 'Diagnostics')}
        >
          {$tr('View evidence')}
        </button>{/if}
    </div>
  {/if}
  {#if guided}
    <section class="first-lab" aria-label="{$tr('Button lab')}">
      <div>
        <strong>{sample === 'f429-noop' ? $tr('Control · No GPIO writes') : $tr('First lab · Button to LED')}</strong>
        <span>
          {$tr('Hold B1')} {#if canvas?.buttonKey('b1')}
            {$tr('or press')} <kbd>{canvas.buttonKey('b1')}</kbd>{/if} {$tr('while running, then release.')}
        </span>
      </div>
      <div class="lab-path">
        <b>{$tr('PC13 · Input')}</b>
        {sample === 'f429-noop' ? $tr('· No write ·') : $tr('→ Firmware →')} <b>{$tr('PB0 · Output')}</b>
      </div>
      <span class="grow"></span>
      {#if !dock?.hasCommand('logic.capture')}
        <small>{$tr('Enable Logic Analyzer in Plugins for capture.')}</small>
      {:else if !running && snapshot?.position === 0}
        <button class="primary" disabled={blocked || snapshot.wiring_pending} onclick={() => guarded(runLab)}>
          {$tr('Run + capture')}
        </button>
      {:else}
        <span>{sample === 'f429-noop' ? $tr('Does LD1 stay off?') : $tr('Watch LD1 and both traces.')}</span>
      {/if}
      <a
        href={'?demo=' + (sample === 'f429-noop' ? 'f429-button-led-uart' : 'f429-noop')}
        target="_blank"
        rel="noopener"
      >
        {sample === 'f429-noop' ? $tr('Try LED') : $tr('Try no-op')} ↗
      </a>
    </section>
  {:else if activeSample}
    <p class="demo-hint">
      {$tr(activeSample.hint)}
    </p>
  {/if}
  {#if error}<div class="alert" role="alert">
      {$tr(error)}<button aria-label="{$tr('Dismiss error')}" onclick={() => (error = '')}>×</button>
    </div>{/if}
  {#if meta && desc}{#key target + ':' + version}<CircuitCanvas
        bind:this={canvas}
        fitOnResize={true}
        shortcuts={visible && !blocked && running && !!active}
        {pinActions}
        {meta}
        catalog={desc.part_catalog}
        oncatalog={(parts) => {
          if (desc) desc = { ...desc, part_catalog: parts };
        }}
        {host}
        saved={board}
        {layout}
        {snapshot}
        {frames}
        onsaved={(b, l) => {
          board = b;
          layout = l;
        }}
        onerror={fail}
      />{/key}
    <div class="project-actions">
      <span class="eyebrow">{$tr('Project')}</span><button
        onclick={() => canvas && download('boardecho.circuit.json', canvas.draftDocument())}
      >
        {$tr('Export circuit')}
      </button>
      <label class="file-btn">
        {$tr('Import circuit')}<input
          type="file"
          accept=".json,.toml"
          onchange={(e) => {
            const f = e.currentTarget.files?.[0];
            e.currentTarget.value = '';
            if (f)
              void switchTo(async () => {
                const toml = f.name.endsWith('.board.toml');
                if (toml && f.size > 262144) throw Error('Board pack exceeds 256 KiB.');
                const imported = toml ? await host.importBoard(await f.text(), f.name) : undefined;
                const doc = imported
                  ? { target: imported.chip, board: { ...imported.board, use_reference_board: false } }
                  : JSON.parse(await f.text());
                if (imported && doc.target !== target) {
                  await select(doc.target);
                }

                if (doc.target && doc.target !== target) throw Error('Circuit target mismatch');
                if (doc?.format === 'twinbench.experiment')
                  throw Error('Use Open experiment instead of Import circuit.');
                if (doc?.format_version && doc?.inputs)
                  throw Error('Use Replay → Import transcript for input recordings.');
                const b = doc.board ?? doc;
                const v = await host.validateBoard(target, b);
                if (!v.ok) throw Error(v.errors.join('; '));
                canvas?.importDraft(b, doc.layout ?? {});
                carrier = imported ? f.name : '';
              });
          }}
        />
      </label>{#if dockTabs.includes(isS3 ? 'Diagnostics' : 'Replay')}<button
          onclick={() => (tab = isS3 ? 'Diagnostics' : 'Replay')}
        >
          {isS3 ? $tr('Run evidence') : $tr('Record / Replay')}
        </button>{/if}{#if caps?.customBuild && onOpenBuildConfig}<button onclick={onOpenBuildConfig}>
          {$tr('Build settings')}
        </button>{/if}
    </div>
    {#key host}<Dock
        bind:this={dock}
        {mode}
        bind:dockTabs
        bind:pinActions
        {host}
        {meta}
        {snapshot}
        controlled={unavailable}
        {firmware}
        kernelVersion={desc.kernel_version}
        {uart}
        {diagnostics}
        onclear={clear}
        onerror={fail}
        onreplay={replayed}
        bind:tab
      />{/key}{:else}<p class="loading">{$tr('Opening the hardware workbench…')}</p>{/if}
</div>
