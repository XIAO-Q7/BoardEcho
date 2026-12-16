<script lang="ts">
  import { translate as tr } from './locale';
  import {
    SvelteFlow,
    Background,
    Controls,
    ConnectionMode,
    type Node,
    type Edge,
    type Connection,
  } from '@xyflow/svelte';
  import { onMount, setContext, tick, untrack } from 'svelte';
  import { ButtonHolds, keyLabels, shortcutAllowed } from './button-keys';
  import type {
    BoardMeta,
    Board,
    BoardPart,
    PartSchema,
    PartType,
    Scalar,
    WorkbenchHost,
    Layout,
    StateSnapshot,
    Frame,
  } from '@boardecho/protocol';
  import { merged, wire, editPart, names, type CanvasContext } from './circuit';
  import PartConfigModal from './PartConfigModal.svelte';
  import type { Params } from './part-config';
  import McuNode from './McuNode.svelte';
  import PartNode from './PartNode.svelte';
  import FlowFit from './FlowFit.svelte';
  import WirePicker from './WirePicker.svelte';
  import PartsLibrary from './PartsLibrary.svelte';
  let {
    meta,
    shortcuts = false,
    fitOnResize = false,
    pinActions,
    catalog,
    host,
    saved,
    layout,
    snapshot,
    frames,
    oncatalog,
    onsaved,
    onerror,
  }: {
    meta: BoardMeta;
    shortcuts?: boolean;
    fitOnResize?: boolean;
    pinActions: import('@boardecho/protocol').PinAction[];
    catalog: PartSchema[];
    host: WorkbenchHost;
    saved: Board;
    layout: Layout;
    snapshot?: StateSnapshot;
    frames: Record<string, Frame>;
    oncatalog: (parts: PartSchema[]) => void;
    onsaved: (b: Board, l: Layout) => void;
    onerror: (e: unknown) => void;
  } = $props();
  let draft: Board = $state(untrack(() => structuredClone($state.snapshot(saved)))),
    pos: Layout = $state(untrack(() => structuredClone($state.snapshot(layout))));
  const circuitDirty = $derived(JSON.stringify(draft) !== JSON.stringify(saved));
  const dirty = $derived(circuitDirty || JSON.stringify(pos) !== JSON.stringify(layout));
  // Keyboard mappings live in layout but change how the experiment is driven.
  export function switchState() {
    if (configuring || busy) return 'busy';
    const keysChanged = [...Object.keys(pos), ...Object.keys(layout)].some(id => pos[id]?.key !== layout[id]?.key);
    return circuitDirty || keysChanged ? 'confirm' : 'ready';
  }
  let kind: PartType = $state('led'),
    selected = $state(''),
    configuring = $state(false),
    netIndex = $state(-1),
    endpoint = $state(''),
    msg = $state(''),
    error = $state(false),
    busy = $state(false);
  let fit: () => void = () => {};
  let area: HTMLDivElement;
  // The linked lesson changes toolbar height after the ELF arrives. Wait for
  // XYFlow to measure its resized container; don't reset zoom on normal edits.
  $effect(() => {
    if (!fitOnResize) return;
    let frame = 0;
    const observer = new ResizeObserver(() => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => fit());
    });
    observer.observe(area);
    return () => {
      observer.disconnect();
      cancelAnimationFrame(frame);
    };
  });
  let receipt = $state<{ generation: number; text: string }>();
  const nodeTypes = { mcu: McuNode, part: PartNode };
  const model = $derived(merged(meta, draft));
  const available = $derived(
    meta.pins.some((p) => p.adc) ? catalog : catalog.filter((c) => c.type !== 'signal_generator'),
  );
  const part = $derived(model.parts.find((p) => p.id === selected)),
    schema = $derived(catalog.find((s) => s.type === part?.type)),
    net = $derived(model.nets[netIndex]);
  const lockedWire = $derived(
    net?.locked && meta.reference_board.nets.some((n) => n.pins.includes(endpoint)),
  );
  let menu: HTMLDialogElement,
    probe = $state('');
  function pinMenu(id: string, event?: MouseEvent) {
    if (!pinActions.length) return;
    event?.preventDefault();
    event?.stopPropagation();
    probe = id || meta.pins[0]?.id || '';
    menu.showModal();
  }
  const bindings = $derived.by(() => {
    const keys = new Map<string, string>();
    for (const p of model.parts) {
      const code = pos[p.id]?.key;
      if (p.type === 'button' && code && keyLabels.has(code)) {
        // Ignore ambiguous imported shortcuts rather than guessing which switch to drive.
        keys.set(code, keys.has(code) ? '' : p.id);
      }
    }
    return keys;
  });
  const buttons = new ButtonHolds((part, value) => cx.input({ kind: 'press', part, value }));
  const cx: CanvasContext = {
    buttons,
    binding: buttonKey,
    selectButton: (id) => {
      selected = id;
      netIndex = -1;
    },
    pinMenu,
    configure,
    live: (id) => snapshot?.parts[id]?.view ?? {},
    frame: (id) => frames[id],
    generation: () => snapshot?.generation,
    input: async (i) => {
      const generation = snapshot?.generation;
      try {
        const r = await host.sendInput(i);
        if (generation === undefined || generation !== snapshot?.generation) return;
        const action = i.kind === 'press' ? (i.value ? 'pressed' : 'released') : i.kind;
        const part = 'part' in i ? i.part : i.component;
        const at = 'accepted_position' in r ? `position ${r.accepted_position}` : `cycle ${r.cycle}`;
        receipt = { generation, text: `${part} ${action} · ${at}` };
      } catch (e) {
        onerror(e);
      }
    },
    inspect: (r) => host.inspect(r),
  };
  setContext('tb-circuit', cx);
  export function buttonKey(id: string) {
    const code = pos[id]?.key;
    return code && bindings.get(code) === id ? keyLabels.get(code) : undefined;
  }
  const generation = $derived(snapshot?.generation);
  $effect.pre(() => {
    generation;
    buttons.forget();
  });
  $effect(() => {
    if (!shortcuts) untrack(() => buttons.release());
  });
  function keyDown(e: KeyboardEvent) {
    const part = bindings.get(e.code);
    if (
      !part ||
      !shortcuts ||
      document.hidden ||
      !shortcutAllowed(e) ||
      snapshot?.parts[part]?.type !== 'button'
    )
      return;
    // Claim a mapped key before the canvas can move a node or the Gamepad can send UART.
    e.preventDefault();
    e.stopPropagation();
    if (!e.repeat) buttons.down(e.code, part);
  }
  onMount(() => {
    const keyUp = (e: KeyboardEvent) => buttons.up(e.code);
    const release = () => buttons.release();
    document.addEventListener('keydown', keyDown, true);
    document.addEventListener('keyup', keyUp, true);
    document.addEventListener('visibilitychange', release);
    window.addEventListener('blur', release);
    return () => {
      document.removeEventListener('keydown', keyDown, true);
      document.removeEventListener('keyup', keyUp, true);
      document.removeEventListener('visibilitychange', release);
      window.removeEventListener('blur', release);
      release();
    };
  });
  function bindButton(code: string) {
    const node = nodes.find((n) => n.id === selected);
    if (!node || (code && (!keyLabels.has(code) || bindings.has(code)))) return;
    buttons.release(selected);
    const { x, y } = node.position;
    change(draft, { ...pos, [selected]: { x, y, ...(code ? { key: code } : {}) } });
  }
  let nodes: Node[] = $state.raw([]),
    edges: Edge[] = $state.raw([]);
  const colors = [
    '#477b8b',
    '#668ea0',
    '#527781',
    '#7899a1',
    '#76b9a7',
    '#74b0a0',
    '#6696a3',
    '#79a997',
    '#6e9fb2',
    '#95e094',
    '#7cb5f3',
    '#e69189',
    '#e0b670',
  ];
  const owner = (p: string) => (meta.pins.some((pin) => pin.id === p) ? 'mcu' : p.split('.')[0]);
  function rebuildNodes(auto = false) {
    const wires = model.nets.flatMap((n) => n.pins),
      leftParts = model.parts.filter((p) => p.type === 'lan8742a' || p.type === 'button');
    const leftPins = model.nets
      .filter((n) => leftParts.some((p) => n.pins.some((x) => x.startsWith(p.id + '.'))))
      .flatMap((n) => n.pins);
    nodes = [
      {
        id: 'mcu',
        type: 'mcu',
        position: (!auto && pos.mcu) || { x: 0, y: 0 },
        data: { meta, used: wires, left: leftPins },
      },
      ...model.parts.map((p) => {
        const left = leftParts.includes(p),
          column = left ? leftParts : model.parts.filter((x) => !leftParts.includes(x)),
          idx = column.indexOf(p);
        const pins = catalog.find((c) => c.type === p.type)?.pins.map((x) => x.name) ?? [
          ...new Set(wires.filter((w) => w.startsWith(p.id + '.')).map((w) => w.split('.')[1])),
        ];
        return {
          id: p.id,
          type: 'part',
          position: (!auto && pos[p.id]) || {
            x: left ? -290 : 360 + Math.floor(idx / 4) * 228,
            y: left
              ? p.type === 'lan8742a'
                ? 0
                : leftParts.some((x) => x.type === 'lan8742a')
                  ? 235 + (idx - 1) * 126
                  : 40 + idx * 126
              : (idx % 4) * 126 + 12,
          },
          data: {
            schema: catalog.find((c) => c.type === p.type),
            part: p,
            pins,
            left,
            configurable:
              !!catalog.find((c) => c.type === p.type)?.dynamic ||
              Object.keys(catalog.find((c) => c.type === p.type)?.params ?? {}).length > 0,
          },
          selected: selected === p.id,
        };
      }),
    ];
  }
  function rebuildEdges() {
    edges = model.nets.flatMap((n, i) =>
      n.pins.slice(1).map((end, j) => ({
        id: 'n' + i + '-' + j,
        source: owner(n.pins[0]),
        sourceHandle: n.pins[0],
        target: owner(end),
        targetHandle: end,
        style: 'stroke:' + colors[i % colors.length] + ';stroke-width:' + (netIndex === i ? 4 : 1.8),
        data: { index: i, end },
        interactionWidth: 16,
      })),
    );
  }
  $effect(() => {
    model;
    pos;
    catalog;
    untrack(rebuildNodes);
  });
  $effect(() => {
    model;
    netIndex;
    untrack(rebuildEdges);
  });
  $effect(() => {
    const id = selected;
    // Keep XYFlow's measured bounds when selection changes. Throwing those
    // away briefly hides the node between the two clicks of a double-click.
    untrack(() => {
      if (nodes.some((n) => !!n.selected !== (id === n.id)))
        nodes = nodes.map((n) => (!!n.selected === (id === n.id) ? n : { ...n, selected: id === n.id }));
    });
  });
  // One step = one completed edit. Replay, simulation state and saved hardware
  // are deliberately outside this history. A new canvas owns a fresh journal.
  type Edit = { board: Board; layout: Layout };
  let past = $state.raw<Edit[]>([]),
    future = $state.raw<Edit[]>([]);
  let copied = $state.raw<BoardPart>();
  let revision = 0;
  function capture(): Edit {
    return { board: $state.snapshot(draft), layout: $state.snapshot(pos) };
  }
  function change(b: Board, l = pos) {
    if (
      (draft === b || JSON.stringify(draft) === JSON.stringify(b)) &&
      (l === pos || JSON.stringify(l) === JSON.stringify(pos))
    )
      return;
    past = [...past.slice(-49), capture()];
    future = [];
    revision++;
    draft = b;
    pos = l;
    msg = '';
    error = false;
  }
  function moveHistory(redo = false) {
    const next = (redo ? future : past).at(-1);
    if (!next || busy || configuring) return;
    const prev = capture();
    past = redo ? [...past, prev] : past.slice(0, -1);
    future = redo ? future.slice(0, -1) : [...future, prev];
    revision++;
    buttons.release();
    draft = next.board;
    pos = next.layout;
    selected = '';
    netIndex = -1;
    error = false;
    msg = '';
  }
  const canCopy = $derived(!!part?.type && !part.locked);
  function copyPart() {
    if (!part || !canCopy) return;
    copied = $state.snapshot(part);
    error = false;
    msg = 'Copied ' + part.id + ' · paste without wires or keys';
  }
  function pastePart() {
    if (!copied?.type) return;
    add(copied.type, copied.params);
  }
  function editKey(e: KeyboardEvent) {
    if (
      busy ||
      configuring ||
      e.defaultPrevented ||
      e.isComposing ||
      e.altKey ||
      !area?.getClientRects().length
    )
      return;
    const node = e.target;
    if (
      !(node instanceof HTMLElement) ||
      (node !== document.body && !area.closest('.workbench')?.contains(node)) ||
      node.closest('.dock') ||
      node.isContentEditable ||
      node.closest('input,textarea,select,dialog,[role="textbox"]') ||
      document.querySelector('dialog[open]')
    )
      return;
    const key = e.key.toLowerCase();
    if (e.ctrlKey || e.metaKey) {
      if (key === 's' && !e.shiftKey) {
        if (dirty) void save();
      } else if (key === 'z') moveHistory(e.shiftKey);
      else if (key === 'y') moveHistory(true);
      else if (key === 'c' && !e.shiftKey && canCopy && !window.getSelection()?.toString()) copyPart();
      else if (key === 'v' && !e.shiftKey && copied) pastePart();
      else return;
    } else if (key === 'delete' && ((part && !part.locked) || (net && !lockedWire))) del();
    else return;
    e.preventDefault();
  }
  let fileInput: HTMLInputElement, library: PartsLibrary;
  async function importPlugin(file: File | undefined) {
    if (!file) return;
    busy = true;
    error = false;
    try {
      if (file.size > 8 * 1024 * 1024) throw Error('Part module exceeds 8 MiB');
      const r = await host.registerPartPlugin(new Uint8Array(await file.arrayBuffer()), file.name);
      oncatalog((await host.describe()).part_catalog);
      kind = r.part.type;
      msg = 'Registered ' + (r.part.display_name ?? kind);
    } catch (e) {
      error = true;
      msg = String(e);
    } finally {
      busy = false;
      fileInput.value = '';
    }
  }
  function add(type: PartType, params?: Params) {
    let n = 1;
    const prefix = type.replaceAll('-', '_');
    while (model.parts.some((p) => p.id === prefix + n)) n++;
    const id = prefix + n;
    change({ ...draft, parts: [...draft.parts, { id, type, ...(params ? { params: { ...params } } : {}) }] });
    selected = id;
    netIndex = -1;
  }
  const pinLabel = (id: string) => meta.pins.find((p) => p.id === id)?.label ?? id;
  async function joinPins(a: string, b: string) {
    const next = wire(meta, draft, a, b);
    const label = `${pinLabel(a)} ↔ ${pinLabel(b)}`;
    if (next === draft) {
      if (!error) msg = label + ' · already connected';
      return;
    }
    change(next);
    netIndex = -1;
    const at = revision;
    msg = label + ' · checking draft…';
    try {
      await validate($state.snapshot(draft));
      if (revision === at) msg = label + ' · unsaved draft';
    } catch (e) {
      if (revision !== at) return;
      msg = label + ' · ' + (e as Error).message + ' · Undo to remove';
      error = true;
    }
  }
  function connect(c: Connection) {
    if (c.sourceHandle && c.targetHandle) void joinPins(c.sourceHandle, c.targetHandle);
    return null;
  }
  function del() {
    if (part && !part.locked) {
      buttons.release(selected);
      const p = { ...pos };
      delete p[selected];
      change(
        {
          ...draft,
          parts: draft.parts.filter((p) => p.id !== selected),
          nets: draft.nets
            .map((n) => ({ ...n, pins: n.pins.filter((p) => !p.startsWith(selected + '.')) }))
            .filter((n) => n.pins.length > 1),
        },
        p,
      );
    } else if (net && !lockedWire)
      change({
        ...draft,
        nets: draft.nets
          .map((n) => (n.pins.includes(endpoint) ? { ...n, pins: n.pins.filter((p) => p !== endpoint) } : n))
          .filter(
            (n) =>
              n.pins.length > 1 &&
              (draft.use_reference_board === false ||
                !meta.reference_board.nets.some(
                  (r) => r.pins.length === n.pins.length && r.pins.every((p) => n.pins.includes(p)),
                )),
          ),
      });
    selected = '';
    netIndex = -1;
  }
  function configure(id: string) {
    const target = model.parts.find((p) => p.id === id);
    if (
      !target ||
      (!catalog.find((s) => s.type === target.type)?.dynamic &&
        !Object.keys(catalog.find((s) => s.type === target.type)?.params ?? {}).length)
    )
      return;
    selected = id;
    netIndex = -1;
    configuring = true;
  }
  function checkId(id: string) {
    if (id === selected) return '';
    if (part?.locked) return 'Reference part IDs are locked.';
    if (!/^[a-zA-Z_]\w*$/.test(id) || id === 'mcu' || model.parts.some((p) => p.id === id))
      return 'Choose a unique part ID using letters, digits or underscores.';
    return '';
  }
  function candidate(id: string, params?: Params) {
    const problem = checkId(id);
    if (problem) throw Error(problem);
    const old = selected;
    const board = editPart($state.snapshot(draft), old, { id, ...(params ? { params } : {}) });
    const layout = $state.snapshot(pos);
    if (id !== old) {
      board.nets = board.nets.map((n) => ({
        ...n,
        pins: n.pins.map((pin) => (pin.startsWith(old + '.') ? id + pin.slice(old.length) : pin)),
      }));
      if (layout[old]) {
        layout[id] = layout[old];
        delete layout[old];
      }
    }
    return { board, layout };
  }
  function rename(id: string) {
    if (id === selected) return;
    try {
      const c = candidate(id);
      buttons.release(selected);
      change(c.board, c.layout);
      selected = id;
    } catch (e) {
      error = true;
      msg = (e as Error).message;
    }
  }
  async function validate(b: Board) {
    const r = await host.validateBoard(meta.id, b);
    if (!r.ok) throw Error(r.errors.join('; '));
  }
  async function persist(b: Board, l: Layout) {
    await validate(b);
    await host.saveCircuit(b, l, meta.id);
    onsaved(b, l);
  }
  async function applyConfig(id: string, params: Params, save: boolean) {
    const c = candidate(id, params);
    busy = true;
    try {
      if (save) await persist(c.board, c.layout);
      if (selected !== id) buttons.release(selected);
      change(c.board, c.layout);
      selected = id;
    } finally {
      busy = false;
    }
  }
  function param(k: string, v: Scalar) {
    change(
      editPart(draft, selected, {
        params: { ...draft.parts.find((p) => p.id === selected)?.params, [k]: v },
      }),
    );
  }
  export function hasUnsavedChanges() {
    return configuring || dirty || busy;
  }
  export function draftDocument() {
    return { target: meta.id, board: $state.snapshot(draft), layout: $state.snapshot(pos) };
  }
  export function importDraft(b: Board, l: Layout = {}, replay = false) {
    buttons.release();
    configuring = false;
    change({ ...b, parts: b.parts ?? [], nets: b.nets ?? [] }, l);
    if (replay) {
      past = [];
      future = [];
      copied = undefined;
    }
    selected = '';
    netIndex = -1;
  }
  export async function save() {
    if (busy || configuring) return false;
    busy = true;
    revision++;
    const b = $state.snapshot(draft),
      l = $state.snapshot(pos);
    try {
      await persist(b, l);
      msg = '';
      error = false;
      return true;
    } catch (e) {
      error = true;
      msg = (e as Error).message;
      return false;
    } finally {
      busy = false;
    }
  }
</script>

<svelte:window onkeydown={editKey} />
<section class="canvas-pane">
  <div class="canvas-bar">
    <div class="label">{$tr('Circuit canvas')}</div>
    {#if pinActions.length}<button
        onclick={() => pinMenu(net?.pins.find((id) => owner(id) === 'mcu') ?? probe)}
      >
        {$tr('Pin tools')}
      </button>{/if}
    <span class="divider"></span><button onclick={() => library.open()} disabled={busy} class="browse">
      {$tr('Browse parts')}
    </button>
    <select aria-label="{$tr('Part library')}" bind:value={kind}>
      {#each available as c}<option value={c.type}>{$tr(c.display_name ?? names[c.type] ?? c.type)}</option>{/each}
    </select><button onclick={() => add(kind)}>{$tr('＋ Add')}</button><button
      disabled={busy}
      onclick={() => fileInput.click()}
    >
      + .part.wasm
    </button><input
      hidden
      type="file"
      accept=".wasm"
      aria-label="{$tr('Import part plugin')}"
      bind:this={fileInput}
      onchange={(e) => importPlugin(e.currentTarget.files?.[0])}
    />
    <div class="edit-tools">
      <button
        title="{$tr('Undo · Ctrl/⌘ Z')}"
        aria-label="{$tr('Undo')}"
        disabled={busy || !past.length}
        onclick={() => moveHistory()}
      >
        ↶
      </button>
      <button
        title="{$tr('Redo · Ctrl/⌘ Shift Z')}"
        aria-label="{$tr('Redo')}"
        disabled={busy || !future.length}
        onclick={() => moveHistory(true)}
      >
        ↷
      </button>
      <button
        title="{$tr('Copy selected part · Ctrl/⌘ C')}"
        aria-label="{$tr('Copy part')}"
        disabled={!canCopy}
        onclick={copyPart}
      >
        {$tr('Copy')}
      </button>
      <button
        title="{$tr('Paste without wires or keys · Ctrl/⌘ V')}"
        aria-label="{$tr('Paste part')}"
        disabled={!copied}
        onclick={pastePart}
      >
        {$tr('Paste')}
      </button>
    </div>
    <button onclick={del} disabled={(!part || part.locked) && (!net || lockedWire)}> {$tr('Delete')} </button><span
      class="grow"
    ></span><button
      onclick={() => {
        rebuildNodes(true);
        change(
          draft,
          Object.fromEntries(
            nodes.filter((n) => pos[n.id]?.key).map((n) => [n.id, { ...n.position, key: pos[n.id].key }]),
          ),
        );
        void tick().then(fit);
      }}
    >
      {$tr('Auto-layout')}
    </button><button onclick={() => fit()}>{$tr('Fit view')}</button><button
      disabled={!dirty}
      onclick={() => {
        importDraft(saved, layout);
        msg = '';
      }}
    >
      {$tr('Revert')}
    </button><button class="save" disabled={!dirty || busy} onclick={save}>{$tr('Save circuit')}</button>
  </div>
  <dialog class="pin-dialog" bind:this={menu} aria-label="{$tr('Pin tools')}">
    <div class="dock-line">
      <strong>{$tr('Pin tools')}</strong><span class="grow"></span><button
        aria-label="{$tr('Close pin tools')}"
        onclick={() => menu.close()}
      >
        {$tr('Close')}
      </button>
    </div>
    <div class="dock-line">
      <select aria-label="{$tr('Probe pin')}" bind:value={probe}>
        {#each meta.pins as p}<option value={p.id}>{p.label} · {p.id}</option>{/each}
      </select>
      {#each pinActions as action (action.id)}<button
          disabled={!probe}
          onclick={async () => {
            const pin = meta.pins.find((p) => p.id === probe);
            if (!pin) return;
            menu.close();
            try {
              await action.run(pin);
            } catch (e) {
              onerror(e);
            }
          }}
        >
          {$tr(action.title)}
        </button>{/each}
    </div>
  </dialog>
  <PartsLibrary
    bind:this={library}
    catalog={available}
    add={(type) => {
      kind = type;
      add(type);
    }}
  />
  <div class="canvas-area" bind:this={area}>
    <SvelteFlow
      bind:nodes
      bind:edges
      {nodeTypes}
      colorMode="dark"
      minZoom={0.12}
      maxZoom={3}
      connectionMode={ConnectionMode.Loose}
      onbeforeconnect={connect}
      deleteKey={null}
      onnodeclick={({ node }) => {
        selected = node.id;
        netIndex = -1;
      }}
      onedgeclick={({ edge }) => {
        selected = '';
        netIndex = Number(edge.data?.index);
        endpoint = String(edge.data?.end);
      }}
      onpaneclick={() => {
        selected = '';
        netIndex = -1;
      }}
      onnodedragstop={({ nodes: moved }) => {
        change(draft, {
          ...pos,
          ...Object.fromEntries(moved.map((n) => [n.id, { ...pos[n.id], x: n.position.x, y: n.position.y }])),
        });
      }}
    >
      <Controls orientation="horizontal" showFitView={false} showLock={false} />
      <Background gap={19} patternColor="var(--grid-dot, #374754)" /><FlowFit
        ready={(f) => {
          fit = f;
        }}
      />
    </SvelteFlow>
    {#if part || net}<aside class="inspector">
        <button
          class="closer"
          aria-label="{$tr('Close inspector')}"
          onclick={() => {
            selected = '';
            netIndex = -1;
          }}
        >
          ×
        </button>
        <div class="eyebrow">{$tr('Inspector')}</div>
        {#if part}<h3>
            {part.id} <small>{part.locked ? $tr('Locked') : $tr(names[part.type!] ?? part.type ?? '')}</small>
          </h3>
          <label>
            {$tr('Part ID')}<input
              disabled={part.locked}
              value={part.id}
              onchange={(e) => rename(e.currentTarget.value)}
            />
          </label>
          {#if part.type === 'button'}
            <label>
              {$tr('Key')}
              <select
                aria-label="{$tr('Keyboard binding')}"
                disabled={busy}
                value={pos[part.id]?.key ?? ''}
                onchange={(e) => bindButton(e.currentTarget.value)}
              >
                <option value="">{$tr('Unbound')}</option>
                {#each keyLabels as [code, label]}
                  {@const taken = bindings.has(code) && bindings.get(code) !== part.id}
                  <option value={code} disabled={taken}>{label}{taken ? $tr('· in use') : ''}</option>
                {/each}
              </select>
            </label>
            <small>
              {pos[part.id]?.key && !cx.binding(part.id)
                ? $tr('Invalid or duplicate key. Choose another.')
                : $tr('While running · overrides Gamepad. Save to keep.')}
            </small>
          {/if}
          {#if schema && Object.keys(schema.params).length}<button
              class="inspector-config"
              onclick={() => configure(part!.id)}
            >
              {$tr('Configure parameters…')}
            </button>{/if}
          {#each Object.entries(schema?.params ?? {}) as [k, v]}<label>
              {v.label ?? k}{#if v.options}<select
                  value={part.params?.[k] ?? v.default}
                  onchange={(e) => param(k, e.currentTarget.value)}
                >
                  {#each v.options as opt}<option value={opt}>{opt}</option>{/each}
                </select>{:else if v.type === 'boolean'}<input
                  type="checkbox"
                  checked={Boolean(part.params?.[k] ?? v.default)}
                  onchange={(e) => param(k, e.currentTarget.checked)}
                />{:else}<input
                  type={v.type === 'integer' ? 'number' : 'text'}
                  min={v.min}
                  max={v.max}
                  step={v.step}
                  value={part.params?.[k] ?? v.default}
                  onchange={(e) =>
                    param(k, v.type === 'integer' ? Number(e.currentTarget.value) : e.currentTarget.value)}
                />{/if}
            </label>{/each}
          {#if schema?.pins.length}
            {#key part.id}<WirePicker
                {schema}
                id={part.id}
                {meta}
                nets={model.nets}
                connect={joinPins}
              />{/key}
          {/if}
        {:else if net}<h3>{$tr('Net')} {netIndex + 1} <small>{lockedWire ? $tr('Locked') : ''}</small></h3>
          <p>{net.pins.join(' ↔ ')}</p>
          <label>
            {$tr('Pull')}<select
              disabled={net.locked}
              value={net.pull ?? 'none'}
              onchange={(e) =>
                change({
                  ...draft,
                  nets: draft.nets.map((n) =>
                    n.pins.every((p) => net.pins.includes(p))
                      ? { ...n, pull: e.currentTarget.value as 'up' | 'down' | 'none' }
                      : n,
                  ),
                })}
            >
              {#each ['none', 'up', 'down'] as p}<option>{p}</option>{/each}
            </select>
          </label>{/if}
      </aside>{/if}
  </div>
  <footer class="canvas-foot" class:error>
    <span data-testid="circuit-status" role="status">
      {msg ||
        (dirty ? $tr('Unsaved draft') : snapshot?.wiring_pending ? $tr('Saved · pending reload') : $tr('Saved circuit'))}
    </span>
    {#if receipt && receipt.generation === snapshot?.generation}
      <span data-testid="input-receipt">{$tr('Accepted:')} {receipt.text}</span>
    {/if}
    <span>{model.parts.length} {$tr('parts ·')} {model.nets.length} {$tr('nets · drag pins to wire')}</span>
  </footer>
</section>

{#if configuring && part && schema}
  <PartConfigModal
    {part}
    {schema}
    {checkId}
    validate={(id, p) => validate(candidate(id, p).board)}
    apply={applyConfig}
    close={() => (configuring = false)}
  />
{/if}
