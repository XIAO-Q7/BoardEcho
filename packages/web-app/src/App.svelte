<script lang="ts">
  import { translate as tr, locale } from '../../workbench-ui/src/locale';
  import FileTree from './FileTree.svelte';
  import { onMount, tick } from 'svelte';
  import ExperimentFiles from './ExperimentFiles.svelte';
  import type { ImageSource } from './experiment';
  import { WorkbenchShell, Language, findSample } from '@boardecho/workbench-ui';
  import { BrowserWorkerHost, LocalBridgeHost } from './hosts';
  import { isEsp32S3Board } from '@boardecho/protocol';
  import type { CircuitDocument, Target, LoadResponse, Layout } from '@boardecho/protocol';
  type Config = import('@boardecho/protocol').Esp32S3LoadOptions & {
    board: Target;
    buildCommand: string;
    firmwarePath: string;
    cwd: string;
    loadAddr?: string;
    autoReload: boolean;
  };
  type Workspace = {
    name: string;
    config: Config;
    circuit: CircuitDocument | null;
    layout: Layout;
    gdb: { enabled: boolean; host: string; port: number; attached: boolean; running: boolean };
    load?: LoadResponse;
  };
  let host: BrowserWorkerHost | LocalBridgeHost | undefined = $state.raw(),
    bridge: LocalBridgeHost | undefined = $state.raw(),
    ws: Workspace | undefined = $state(),
    currentLoad: LoadResponse | undefined = $state.raw();
  let entry = $state<ReturnType<typeof findSample>>();
  let shell = $state<WorkbenchShell>(),
    initialImage = $state.raw<ImageSource>(),
    initialCircuit = $state.raw<CircuitDocument>();
  function replaceExperiment(next: BrowserWorkerHost, image: ImageSource) {
    const old = host;
    if (!(old instanceof BrowserWorkerHost)) {
      next.dispose();
      return;
    }
    entry = undefined;
    initialImage = image;
    initialCircuit = next.restored;
    currentLoad = next.lastLoad;
    host = next;
    const url = new URL(location.href);
    url.searchParams.delete('demo');
    history.replaceState(null, '', url);
    void tick().then(() => old.dispose());
  }
  let buildNotice = $state('');
  let files: string[] = $state([]),
    file = $state(''),
    content = $state(''),
    original = $state(''),
    saving = $state(false),
    fileTree = $state(true),
    code = $state(false),
    error = $state(''),
    settings = $state(false),
    cfg: Config | undefined = $state(),
    buildLog = $state(''),
    terminal = $state(false),
    building = $state(false),
    connect = $state(false),
    bridgeURL = $state('');
  let Editor: typeof import('./Editor.svelte').default | undefined = $state.raw(),
    gdbInfo = $state(false),
    copied = $state(false);
  const dirty = $derived(original !== content);
  // An older read (open/discard) must not replace a later selection or keystroke.
  let fileRevision = 0;
  function editContent(text: string) {
    fileRevision++;
    content = text;
  }
  const fail = (e: unknown) => {
    error = (e as Error).message ?? String(e);
  };
  async function guard(f: () => Promise<unknown>) {
    try {
      error = '';
      await f();
    } catch (e) {
      fail(e);
    }
  }
  let dialogError = $state('');
  let dialog = $state<HTMLDialogElement>();
  function showDialog(el: HTMLDialogElement) {
    dialogError = '';
    el.showModal();
    el.querySelector<HTMLInputElement>('[name="bridge-url"]')?.focus();
  }
  async function dialogAction(f: () => unknown) {
    const origin = dialog;
    dialogError = '';
    try {
      await f();
    } catch (e) {
      if (dialog === origin) dialogError = e instanceof Error ? e.message : String(e);
    }
  }
  function openBridge() {
    const url = URL.canParse(bridgeURL) ? new URL(bridgeURL) : null;
    if (
      !url ||
      !['localhost', '127.0.0.1'].includes(url.hostname) ||
      url.protocol !== 'http:' ||
      !url.searchParams.get('token')
    )
      throw Error('Paste the loopback URL with the token printed by the CLI.');
    location.assign(url.href);
  }
  async function refresh() {
    if (!bridge) return;
    ws = await bridge.api<Workspace>('workspace');
    files = (await bridge.api<{ files: string[] }>('fs/tree')).files;
  }
  onMount(() => {
    let disposed = false;
    guard(async () => {
      const url = new URL(location.href);
      const token = url.searchParams.get('token') ?? sessionStorage.getItem('twinbench:bridge');
      if (token) {
        url.searchParams.delete('token');
        history.replaceState(null, '', url);
        const h = await LocalBridgeHost.connect(token);
        if (disposed) {
          h.dispose();
          return;
        }
        bridge = h;
        sessionStorage.setItem('twinbench:bridge', token);
        h.events.addEventListener('message', (event) => {
          const m = (event as CustomEvent).detail;
          if (m.type === 'build-log') buildLog = (buildLog + m.text).slice(-150000);
          if (m.type === 'build-exit') {
            building = false;
            buildNotice = m.firmwareLoaded
              ? ''
              : (m.code === 0 ? 'Build finished without loading a new image.' : 'Build failed.') +
                ' The board has not switched to this build.';
            buildLog +=
              '\nBuild ' +
              (m.code ?? m.signal) +
              (m.firmwareLoaded ? ' · firmware loaded' : '') +
              (m.error ? ' · ' + m.error : '') +
              '\n';
            guard(refresh);
          }
          if (m.type === 'gdb-status' && ws) ws.gdb = m.gdb;
          if (m.type === 'loaded') {
            currentLoad = m.load;
            buildNotice = '';
          }
          if (m.type === 'firmware-changed') buildLog += '\nFirmware changed: ' + m.path + '\n';
        });
        await refresh();
        currentLoad = h.lastLoad ?? ws?.load;
        host = h;
      } else {
        // Only bundled IDs, never caller-supplied resource URLs. Isolate saved lab edits.
        entry = findSample(url.searchParams.get('demo') ?? '');
        host = new BrowserWorkerHost();
        const nav = performance.getEntriesByType('navigation')[0] as PerformanceNavigationTiming | undefined;
        if (nav?.serverTiming.some((s) => s.name === 'boardecho-bridge' || s.name === 'twinbench-bridge')) connect = true;
      }
    });
    return () => {
      disposed = true;
      host?.dispose();
    };
  });
  function setDemoScope(id: string, switched: boolean) {
    if (!(host instanceof BrowserWorkerHost)) return;
    host.setDemo(id);
    // Only record bundled ids, never file names or firmware. Leave the plain
    // workbench URL alone on startup, even if it uses the default sample.
    if (!switched) return;
    const url = new URL(location.href);
    if (id) url.searchParams.set('demo', id);
    else url.searchParams.delete('demo');
    history.replaceState(history.state, '', url);
  }
  async function readCircuit(target: Target, demo?: string) {
    if (host instanceof BrowserWorkerHost) return host.circuit(target, demo);
    const w = await bridge?.api<Workspace>('workspace');
    return w?.circuit?.target === target ? { ...w.circuit, layout: w.layout } : null;
  }
  async function openFile(p: string, discardEdits = false) {
    if (!bridge || !ws) return;
    const revision = ++fileRevision;
    if (p === file && !discardEdits) {
      code = true;
      return;
    }
    if (/\.(elf|bin|hex)$/i.test(p)) {
      const r = await bridge.api<{ content: string }>(
        'fs/file?encoding=base64&path=' + encodeURIComponent(p),
      );
      const cfg = ws.config,
        target = cfg.board;
      const meta = (await bridge.describe()).boards.find((b) => b.id === target);
      const board = (await readCircuit(target))?.board;
      if (revision !== fileRevision || target !== ws.config.board) return;
      if (isEsp32S3Board(meta ?? target)) {
        if (!/\.elf$/i.test(p))
          throw Error('For Flash boot, open Hardware and select a ROM before loading a BIN.');
        await bridge.load({
          target,
          board,
          boot_mode: 'ram_elf',
          elf: { base64: r.content },
          openeth: cfg.openeth,
          execution_mode: cfg.execution_mode,
          openeth_mac: cfg.openeth_mac,
        });
      } else await bridge.load({ target, board, firmware_base64: r.content, load_addr: cfg.loadAddr });
      code = false;
      return;
    }
    if (saving) throw Error(`Wait for ${file} to finish saving before opening another file.`);
    if (dirty && !discardEdits) throw Error('Save or discard the current edit before opening another file.');
    const r = await bridge.api<{ content: string }>('fs/file?path=' + encodeURIComponent(p));
    if (!Editor) Editor = (await import('./Editor.svelte')).default;
    if (revision !== fileRevision) return;
    file = p;
    original = content = r.content;
    code = !discardEdits;
  }
  async function saveFile() {
    if (!bridge || saving || !dirty) return;
    fileRevision++;
    const snapshot = { path: file, content };
    saving = true;
    try {
      await bridge.api('fs/file', 'PUT', snapshot);
      original = snapshot.content;
    } finally {
      saving = false;
    }
  }
  let buildBoards: import('@boardecho/protocol').BoardMeta[] = $state.raw([]);
  async function buildSettings() {
    buildBoards = (await host?.describe())?.boards ?? [];
    if (ws) {
      cfg = structuredClone($state.snapshot(ws.config));
      settings = true;
    }
  }
  async function runBuild() {
    if (dirty) {
      code = true;
      throw Error(`Save or discard changes to ${file} before building.`);
    }
    if (!ws?.config.buildCommand) {
      buildSettings();
      return;
    }
    building = true;
    terminal = true;
    buildLog = '$ ' + ws.config.buildCommand + '\n';
    try {
      await bridge?.api('build/run', 'POST', {});
    } catch (e) {
      building = false;
      throw e;
    }
  }
  const endpoint = $derived(ws?.gdb.enabled ? '127.0.0.1:' + ws.gdb.port : '');
</script>

<header class="mast">
  <div class="identity">
    <svg width="32" height="32" viewBox="0 0 40 40" aria-hidden="true">
      <rect width="40" height="40" rx="9" fill="#073f3b" />
      <path d="M6 23h7V12h8v16h7v-9h6" fill="none" stroke="#faf8ee" stroke-width="3.4" stroke-linejoin="round" />
      <circle cx="28" cy="11" r="3.3" fill="#ff8e50" />
    </svg><strong>BoardEcho</strong><span class="mast-sep">/</span><span>{$tr('Workbench')}</span>
  </div>
  <span class="grow"></span>
  {#if bridge}<button onclick={() => (fileTree = !fileTree)}>{$tr('Workspace')}</button><button
      onclick={() => guard(runBuild)}
      disabled={building || saving}
    >
      {$tr('Build')}
    </button><button onclick={buildSettings}>{$tr('Settings')}</button><button onclick={() => (terminal = !terminal)}>
      {$tr('Output')}
    </button>{#if endpoint}<button onclick={() => (gdbInfo = !gdbInfo)}>
        GDB · {ws?.gdb.running ? $tr('Running') : ws?.gdb.attached ? $tr('Attached') : endpoint}
      </button>{/if}{:else if !bridge}<button onclick={() => (connect = true)}>
      {$tr('Connect local bridge ↗')}
    </button>{/if}
  {#if !bridge && location.pathname.endsWith('/lab/')}
    <a href={'../' + $locale + '/'}>{$locale === 'zh' ? '官网' : 'Home'}</a>
    <a href={'../' + $locale + '/start.html'} target="_blank" rel="noopener">{$locale === 'zh' ? '手册' : 'Manual'}</a>
  {/if}
  <Language />
  <span class="mode-pill"><i></i>{bridge ? $tr('Local IDE') : $tr('Offline browser')}</span>
</header>
{#if error}<div class="alert" role="alert">
    {$tr(error)}<button onclick={() => (error = '')}>{$tr('Dismiss')}</button>{#if !host}<button
        onclick={() => {
          sessionStorage.removeItem('twinbench:bridge');
          location.reload();
        }}
      >
        {$tr('Open offline')}
      </button>{/if}
  </div>{/if}
  <main class="application" class:linked={!!entry}>
    <div class="page-heading">
      <div>
        <div class="eyebrow"><span class="signal-bars">▂▄▆</span> {$tr('Embedded systems lab')}</div>
        <h1>{ws?.name ?? $tr('Circuit workbench')}</h1>
      </div>
      {#if host instanceof BrowserWorkerHost}
        <div class="lab-links">
          {#key host}<ExperimentFiles
              {host}
              read={(replace) => {
                if (!shell) throw Error('Please wait for the board.');
                return shell.experimentDraft(replace);
              }}
              replace={replaceExperiment}
            />{/key}
          {#if !entry}
            <a href="?demo=f429-button-led-uart" target="_blank" rel="noopener" aria-label="{$tr('First lab')}">
              {$tr('First lab')} <span>{$tr('Button → LED ↗')}</span>
            </a>
            <a href="?demo=f429-snake" target="_blank" rel="noopener">{$tr('Snake ↗')}</a>
          {:else}<a href="?" target="_blank" rel="noopener">{$tr('My workbench ↗')}</a>{/if}
        </div>
      {:else}<div class="lab-id">
          <span>{$tr('EXECUTION')}</span><strong>{bridge ? $tr('Local workspace') : $tr('In this browser')}</strong>
        </div>{/if}
    </div>
    {#if buildNotice}<div class="bench-notice" role="status">{buildNotice}</div>{/if}
    <div class="ide">
      {#if bridge && fileTree}<FileTree
          {files}
          selected={file}
          onopen={(p) => guard(() => openFile(p))}
          onrefresh={() => guard(refresh)}
        />{/if}
      <div class="editor-stack">
        {#if bridge && file}<div class="editor-tabs">
            <button class:active={!code} onclick={() => (code = false)}>{$tr('Circuit')}</button><button
              class:active={code}
              onclick={() => (code = true)}
            >
              {file}{dirty ? ' •' : ''}
            </button>{#if code}<button disabled={saving || !dirty} onclick={() => guard(saveFile)}>
                {$tr('Save file')}
              </button><button disabled={saving} onclick={() => guard(() => openFile(file, true))}>
                {$tr('Discard')}
              </button>{/if}
          </div>{/if}
        {#if code && Editor}{#key file}<Editor
              {content}
              path={file}
              onchange={editContent}
              onsave={() => guard(saveFile)}
            />{/key}{/if}
        <div hidden={code}>
          {#if host}{#key host}<WorkbenchShell
                {host}
                bind:this={shell}
                {initialImage}
                {initialCircuit}
                visible={!code}
                {currentLoad}
                onSelectBoard={bridge
                  ? async (board) => {
                      if (ws && board !== ws.config.board) {
                        await bridge?.api('config', 'PUT', { board });
                        ws.config.board = board;
                      }
                    }
                  : undefined}
                initialTarget={ws?.config.board ?? entry?.target ?? 'stm32f429zi'}
                initialDemo={entry?.id}
                setDemoScope={host instanceof BrowserWorkerHost ? setDemoScope : undefined}
                {readCircuit}
                onOpenBuildConfig={bridge ? buildSettings : undefined}
              />{/key}{/if}
        </div>
      </div>
    </div>
    {#if terminal}<section class="build-terminal">
        <header>
          <b>{$tr('Build output')}</b><span class="grow"></span><button
            disabled={!building}
            onclick={() => guard(() => bridge!.api('build/cancel', 'POST'))}
          >
            {$tr('Cancel build')}
          </button><button onclick={() => (terminal = false)}>{$tr('Close')}</button>
        </header>
        <pre>{buildLog || $tr('No build output yet.')}</pre>
      </section>{/if}
    <footer class="page-foot">BoardEcho <span>{$tr('Virtual hardware workbench')}</span></footer>
  </main>
{#if connect || settings || gdbInfo}
  <dialog
    bind:this={dialog}
    use:showDialog
    class="modal"
    aria-labelledby="dialog-heading"
    onclose={() => {
      settings = false;
      connect = false;
      gdbInfo = false;
      copied = false;
    }}
  >
    <button class="closer" aria-label="{$tr('Close dialog')}" onclick={() => dialog?.close()}> × </button>
    <div class="eyebrow">{$tr('Local workspace')}</div>
    {#if connect}<h2 id="dialog-heading">{$tr('Connect local bridge')}</h2>
      <p>{$tr('Start the CLI in your project and paste the URL it prints.')}</p>
      <code>npx --no-install boardecho-workbench --workspace .</code>
      <form
        onsubmit={(e) => {
          e.preventDefault();
          dialogAction(openBridge);
        }}
      >
        <input
          name="bridge-url"
          aria-label="{$tr('Bridge URL')}"
          bind:value={bridgeURL}
          placeholder="http://127.0.0.1:4173/?token=…"
        /><button class="primary">{$tr('Connect')}</button>
      </form>
    {:else if settings && cfg}<h2 id="dialog-heading">{$tr('Build command settings')}</h2>
      <form
        onsubmit={(e) => {
          e.preventDefault();
          const originDialog = dialog;
          dialogAction(async () => {
            await bridge!.api('config', 'PUT', cfg);
            await refresh();
            originDialog?.close();
          });
        }}
      >
        <label>
          {$tr('Target')}<select aria-label="{$tr('Build target')}" bind:value={cfg.board}>
            {#each buildBoards as b}<option value={b.id}>{b.name}</option>{/each}
          </select>
        </label>
        <label>
          {$tr('Build command')}<input bind:value={cfg.buildCommand} placeholder="make firmware" />
        </label><label>{$tr('Working directory')}<input bind:value={cfg.cwd} /></label><label>
          {$tr('Firmware path')}<input bind:value={cfg.firmwarePath} />
        </label><label>
          {$tr('BIN load address')}<input
            value={cfg.loadAddr ?? ''}
            onchange={(e) => (cfg!.loadAddr = e.currentTarget.value || undefined)}
          />
        </label><label>
          <input type="checkbox" bind:checked={cfg.autoReload} /> {$tr('Reload external firmware changes')}
        </label><button class="primary">{$tr('Save settings')}</button>
      </form>
    {:else}<h2 id="dialog-heading">{$tr('GDB connection')}</h2>
      <pre>{'arm-none-eabi-gdb ' +
          (ws?.config.firmwarePath || 'firmware.elf') +
          '\n(gdb) target remote ' +
          endpoint}</pre>
      <pre>{JSON.stringify(
          {
            name: 'BoardEcho',
            type: 'cortex-debug',
            request: 'attach',
            servertype: 'external',
            executable: ws?.config.firmwarePath ?? 'firmware.elf',
            gdbTarget: endpoint,
          },
          null,
          2,
        )}</pre>
      <button
        onclick={() =>
          dialogAction(async () => {
            await navigator.clipboard.writeText('target remote ' + endpoint);
            copied = true;
          })}
      >
        {copied ? $tr('Copied') : $tr('Copy target command')}
      </button>{/if}
    {#if dialogError}<p class="alert" role="alert">{dialogError}</p>{/if}
  </dialog>{/if}
