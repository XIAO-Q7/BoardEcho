// A standalone dock panel. No framework, polling, imports or build step.
/** @type {import('@boardecho/protocol').ToolPlugin} */
export default {
  id: 'example.session-meter',
  title: 'Session Meter',
  version: '1.0.0',
  sdk: 1,
  activate(plugin) {
    plugin.panel({
      id: 'example.meter',
      title: 'Session Meter',
      slot: 'dock',
      mount(root, ctx) {
        const output = document.createElement('pre');
        output.textContent = 'Waiting for a board…';
        root.append(output);
        ctx.host.onState((s) => {
          const engine = ctx.host.capabilities.engine ?? 'wasm';
          const pc = s.pc === undefined ? '—' : `0x${s.pc.toString(16).padStart(8, '0')}`;
          output.textContent = `${engine} · ${s.state} · executed ${s.executed}\nPC ${pc} · position ${s.position} · ${s.simulated_seconds.toFixed(6)} s`;
        });
      },
    });
  },
};
