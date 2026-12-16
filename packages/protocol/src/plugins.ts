import type {
  BoardMeta,
  StateSnapshot,
  WorkbenchHost,
  Diagnostic,
  UartTxChunk,
  TranscriptBundle,
} from './types.js';

import type { PinAction, SignalSource, SignalStop } from './signals.js';
/** Trusted UI modules. SDK compatibility is independent of the kernel ABI. */
export const TOOL_SDK = 1;
/** Payload of memory.open. CPU absolute address or physical NOR offset. */
export interface MemorySelection {
  addr: number;
  size: number;
  space: 'cpu' | 'nor';
  generation: number;
  position: number;
}
type Cleanup = () => void;
export interface ToolPlugin {
  id: string;
  title: string;
  version: string;
  sdk: typeof TOOL_SDK;
  activate(ctx: PluginContext): void | Cleanup;
}
export interface ToolView {
  meta: BoardMeta;
  snapshot?: StateSnapshot;
  controlled: boolean;
  firmware: string;
  kernelVersion: string;
  uart: UartTxChunk[];
  diagnostics: Diagnostic[];
  tab: string;
  clear(log: 'UART' | 'Diagnostics'): void;
  replayed(bundle: TranscriptBundle): void;
}
export interface ToolPanel {
  id: string;
  title: string;
  slot: 'dock' | 'inspect';
  order?: number;
  visible?(view: ToolView): boolean;
  badge?(view: ToolView): number;
  /** Opt in only for dock panels that preserve local form state between visits. */
  keepAlive?: boolean;
  mount(root: HTMLElement, ctx: PluginContext): void | Cleanup;
}
interface Services {
  host: WorkbenchHost;
  view(): ToolView;
  open(tab: string): void;
  error(e: unknown): void;
}
export interface PluginContext extends Services {
  readonly signals: SignalSource;
  pinAction(action: PinAction): Cleanup;
  readonly signal: AbortSignal;
  panel(panel: ToolPanel): Cleanup;
  command(id: string, handler: (arg: unknown) => unknown): Cleanup;
  has(id: string): boolean;
  call(id: string, arg?: unknown): Promise<unknown>;
  onDispose(cleanup: Cleanup): Cleanup;
}

class Scope {
  readonly controller = new AbortController();
  private cleanups = new Set<Cleanup>();
  constructor(private report: Services['error']) {}
  check() {
    if (this.controller.signal.aborted) throw Error('Plugin scope disposed');
  }
  own = (cleanup: Cleanup): Cleanup => {
    this.check();
    if (typeof cleanup !== 'function') throw Error('Expected a cleanup function');
    const stop = () => {
      if (!this.cleanups.delete(stop)) return;
      try {
        cleanup();
      } catch (e) {
        this.report(e);
      }
    };
    this.cleanups.add(stop);
    return stop;
  };
  dispose = () => {
    this.controller.abort();
    for (const stop of [...this.cleanups].reverse()) stop();
  };
}

interface Entry {
  plugin: ToolPlugin;
  scope?: Scope;
}
interface Contribution {
  panel: ToolPanel;
  owner: Scope;
  mount?: Cleanup;
}
const validId = (id: string) => typeof id === 'string' && /^[a-z0-9][a-z0-9._-]*$/i.test(id);
const label = (value: string) => typeof value === 'string' && value.trim();

/** One registry per workbench; never a page-global singleton. */
export class PluginRegistry {
  private entries = new Map<string, Entry>();
  private slots = new Map<string, Contribution>();
  private actions = new Map<string, PinAction>();
  get pinActions() {
    return [...this.actions.values()];
  }
  private commands = new Map<string, (arg: unknown) => unknown>();
  private closed = false;
  constructor(
    private services: Services,
    private changed: Cleanup = () => {},
    private observe: Cleanup = () => {},
  ) {}
  get plugins() {
    return [...this.entries.values()].map(({ plugin, scope }) => ({
      id: plugin.id,
      title: plugin.title,
      version: plugin.version,
      enabled: !!scope,
    }));
  }
  get panels() {
    return [...this.slots.values()].map((x) => x.panel).sort((a, b) => (a.order ?? 100) - (b.order ?? 100));
  }
  has(id: string) {
    this.observe();
    return this.commands.has(id);
  }
  async call(id: string, arg?: unknown) {
    const handler = this.commands.get(id);
    if (!handler) throw Error(`Command unavailable: ${id}`);
    const result = await handler(arg);
    if (this.commands.get(id) !== handler) throw Error(`Command changed: ${id}`);
    return result;
  }
  install(plugin: ToolPlugin, enabled = true) {
    if (this.closed) throw Error('Workbench disposed');
    if (
      !plugin ||
      !validId(plugin.id) ||
      !label(plugin.title) ||
      !label(plugin.version) ||
      typeof plugin.activate !== 'function'
    )
      throw Error('Invalid tool plugin manifest');
    if (plugin.sdk !== TOOL_SDK) throw Error(`Incompatible SDK: expected ${TOOL_SDK}`);
    if (this.entries.has(plugin.id)) throw Error(`Duplicate plugin: ${plugin.id}`);
    const id = plugin.id;
    this.entries.set(id, {
      plugin: {
        id,
        title: plugin.title,
        version: plugin.version,
        sdk: plugin.sdk,
        activate: plugin.activate,
      },
    });
    try {
      if (enabled) this.enable(id);
      else this.changed();
    } catch (e) {
      this.entries.delete(id);
      this.changed();
      throw e;
    }
  }
  enable(id: string) {
    const entry = this.entries.get(id);
    if (!entry) throw Error(`Unknown plugin: ${id}`);
    if (entry.scope) return;
    const scope = new Scope(this.services.error);
    try {
      this.setup(scope, (ctx) => entry.plugin.activate(ctx));
      entry.scope = scope;
    } finally {
      this.changed();
    }
  }
  disable(id: string) {
    const entry = this.entries.get(id);
    if (!entry?.scope) return;
    entry.scope.dispose();
    entry.scope = undefined;
    this.changed();
  }
  remove(id: string) {
    this.disable(id);
    this.entries.delete(id);
    this.changed();
  }
  dispose() {
    this.closed = true;
    for (const id of this.entries.keys()) this.remove(id);
  }
  mount(panel: ToolPanel, root: HTMLElement): Cleanup {
    const item = this.slots.get(panel.id);
    if (!item || item.panel !== panel || item.mount) throw Error(`Panel unavailable: ${panel.id}`);
    const child = new Scope(this.services.error);
    this.setup(child, (ctx) => panel.mount(root, ctx));
    item.mount = item.owner.own(() => {
      item.mount = undefined;
      child.dispose();
    });
    return item.mount;
  }
  private setup(scope: Scope, start: (c: PluginContext) => void | Cleanup) {
    try {
      const cleanup = start(this.context(scope));
      if (cleanup !== undefined && typeof cleanup !== 'function') {
        void Promise.resolve(cleanup).catch(this.services.error);
        throw Error('Plugin setup must be synchronous; return a cleanup function or nothing');
      }
      if (cleanup) scope.own(cleanup);
    } catch (e) {
      scope.dispose();
      throw e;
    }
  }
  private context(scope: Scope): PluginContext {
    const { host, view, error, open } = this.services;
    const subscribe: SignalSource['subscribe'] = async (options, cb) => {
      scope.check();
      let stop: SignalStop | undefined;
      let pending: Promise<void> | undefined;
      let ended = false;
      const release = scope.own(() => {
        if (stop && !ended) {
          pending = stop();
          void pending.catch(error);
        }
      });
      try {
        stop = await host.subscribeSignals(options, (batch) => {
          if (batch.ended) {
            ended = true;
            release();
          }
          if (scope.controller.signal.aborted) return;
          try {
            cb(batch);
          } catch (e) {
            error(e);
          }
        });
        if (scope.controller.signal.aborted) {
          await stop();
          throw Error('Plugin scope disposed');
        }
        return async () => {
          release();
          await pending;
        };
      } catch (e) {
        release();
        throw e;
      }
    };
    // Preserve live lastLoad/capabilities, and own all four event subscriptions.
    const scoped = new Proxy(host, {
      get(target, prop) {
        if (prop === 'subscribeSignals') return subscribe;
        const value = Reflect.get(target, prop);
        if (typeof value !== 'function') return value;
        if (['onState', 'onFrame', 'onCapabilities', 'onError'].includes(String(prop)))
          return (cb: (x: unknown) => void) => {
            scope.check();
            return scope.own(
              value.call(target, (x: unknown) => {
                try {
                  const result = cb(x);
                  if (result !== undefined) void Promise.resolve(result).catch(error);
                } catch (e) {
                  error(e);
                }
              }),
            );
          };
        return (...args: unknown[]) => {
          scope.check();
          return value.apply(target, args);
        };
      },
    });
    return {
      host: scoped,
      signals: { subscribe },
      pinAction: (action) => {
        scope.check();
        const { id, title, run } = action;
        if (!validId(id) || !label(title) || typeof run !== 'function') throw Error('Invalid pin action');
        if (this.actions.has(id)) throw Error(`Duplicate pin action: ${id}`);
        this.actions.set(id, {
          id,
          title,
          run: (pin) => {
            scope.check();
            return run(pin);
          },
        });
        this.changed();
        return scope.own(() => {
          this.actions.delete(id);
          this.changed();
        });
      },
      view,
      error,
      open: (tab) => {
        scope.check();
        open(tab);
      },
      signal: scope.controller.signal,
      onDispose: scope.own,
      panel: (panel) => {
        scope.check();
        if (
          !panel ||
          !validId(panel.id) ||
          !label(panel.title) ||
          !['dock', 'inspect'].includes(panel.slot) ||
          typeof panel.mount !== 'function'
        )
          throw Error('Invalid panel');
        const id = panel.id;
        if (this.slots.has(id)) throw Error(`Duplicate panel: ${id}`);
        if (
          (panel.order != null && !Number.isFinite(panel.order)) ||
          (panel.visible != null && typeof panel.visible !== 'function') ||
          (panel.badge != null && typeof panel.badge !== 'function')
        )
          throw Error('Invalid panel options');
        // These callbacks run during rendering. Do not let a bad predicate tear down
        // the surrounding workspace, or publish a state change during derivation.
        const safe = <T>(fn: ((v: ToolView) => T) | undefined, fallback: T) => {
          if (!fn) return;
          let failed = false;
          return (v: ToolView) => {
            if (failed) return fallback;
            try {
              return fn(v);
            } catch (e) {
              failed = true;
              queueMicrotask(() => {
                if (!scope.controller.signal.aborted) error(Error(`${id}: ${e}`));
              });
              return fallback;
            }
          };
        };
        const item: Contribution = {
          panel: { ...panel, visible: safe(panel.visible, false), badge: safe(panel.badge, 0) },
          owner: scope,
        };
        this.slots.set(id, item);
        this.changed();
        return scope.own(() => {
          item.mount?.();
          this.slots.delete(id);
          this.changed();
        });
      },
      command: (id, handler) => {
        scope.check();
        if (!validId(id) || typeof handler !== 'function') throw Error('Invalid command');
        if (this.commands.has(id)) throw Error(`Duplicate command: ${id}`);
        // A new registration is a new identity even when a module reuses the same handler.
        this.commands.set(id, (arg) => handler(arg));
        this.changed();
        return scope.own(() => {
          this.commands.delete(id);
          this.changed();
        });
      },
      has: (id) => this.has(id),
      call: async (id, arg) => {
        scope.check();
        const result = await this.call(id, arg);
        scope.check();
        return result;
      },
    };
  }
}
