import { isEsp32S3Board, type PluginContext, type ToolPanel, type ToolPlugin } from '@boardecho/protocol';
import { mount, unmount, type Component } from 'svelte';
import Memory from '../MemoryViewer.svelte';
import Flash from './StorageMap.svelte';
import Registers from './Registers.svelte';
import Serial from './SerialTerminal.svelte';
import Diagnostics from './Diagnostics.svelte';
import Replay from './Replay.svelte';
import Gamepad from './Gamepad.svelte';
import logic from './logic-analyzer.mjs';

// Only a DOM adapter. The registry has no Svelte dependency or special built-in path.
function tool(
  id: string,
  title: string,
  component: Component<{ ctx: PluginContext }>,
  panel: Omit<ToolPanel, 'mount' | 'title'> & { title?: string },
): ToolPlugin {
  return {
    id: `twinbench.${id}`,
    title,
    version: '1.0.0',
    sdk: 1,
    activate(plugin) {
      plugin.panel({
        title,
        ...panel,
        mount(target, ctx) {
          const instance = mount(component, { target, props: { ctx } });
          return () => {
            void unmount(instance).catch(ctx.error);
          };
        },
      });
    },
  };
}
export const builtins: ToolPlugin[] = [
  logic,
  tool('gamepad', 'Gamepad', Gamepad, {
    slot: 'dock',
    id: 'Gamepad',
    order: 5,
    keepAlive: true,
    visible: ({ snapshot, meta }) =>
      snapshot?.parts.lcd?.type === 'st7789' &&
      meta.uarts.includes('usart1') &&
      ['up', 'right', 'down', 'left', 'play'].every((id) => snapshot.parts[id]?.type === 'button'),
  }),
  tool('serial', 'Serial Terminal', Serial, {
    slot: 'dock',
    id: 'UART',
    title: 'UART',
    order: 10,
    keepAlive: true,
  }),
  tool('diagnostics', 'Diagnostics', Diagnostics, {
    slot: 'dock',
    id: 'Diagnostics',
    order: 20,
    keepAlive: true,
    badge: (v) => v.diagnostics.length,
  }),
  tool('memory', 'Memory Viewer', Memory, { slot: 'inspect', id: 'memory', order: 20 }),
  tool('flash', 'Flash Map', Flash, { slot: 'inspect', id: 'flash', order: 10 }),
  tool('registers', 'Registers & Breakpoints', Registers, { slot: 'inspect', id: 'registers', order: 30 }),
  tool('replay', 'Input Replay', Replay, {
    slot: 'dock',
    id: 'Replay',
    title: 'Replay',
    order: 40,
    keepAlive: true,
    visible: (v) => !isEsp32S3Board(v.meta),
  }),
];
