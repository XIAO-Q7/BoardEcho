// No imports or build step. Disable Memory Viewer before loading this replacement.
/** @type {import('@boardecho/protocol').ToolPlugin} */
export default {
  id: 'example.flash-reader',
  title: 'Flash Reader',
  version: '1.0.0',
  sdk: 1,
  activate(plugin) {
    plugin.panel({
      id: 'flash-reader',
      title: 'Flash Reader',
      slot: 'inspect',
      order: 15,
      mount(root, ctx) {
        const out = document.createElement('pre');
        out.dataset.testid = 'flash-reader';
        out.textContent = 'Flash Reader · Select a region in Flash map.';
        root.append(out);
        let ticket = 0;
        ctx.command('memory.open', async (request) => {
          const { addr, size, space, generation, position } =
            /** @type {import('@boardecho/protocol').MemorySelection} */ (request);
          const id = ++ticket;
          const load = ctx.host.lastLoad;
          const len = Math.min(size, 16);
          const { hex } = await ctx.host.inspect({
            kind: 'memory',
            addr,
            len,
            core_id: 0,
            space,
            generation,
            position,
          });
          if (ctx.signal.aborted || ticket !== id) return;
          const { snapshot, controlled } = ctx.view();
          if (
            controlled ||
            load !== ctx.host.lastLoad ||
            snapshot?.generation !== generation ||
            snapshot.position !== position ||
            snapshot.state === 'Running'
          )
            return;
          const bytes = hex.match(/[a-f0-9]{2}/gi);
          if (!bytes || bytes.length !== len || hex.length !== len * 2) throw Error('Incomplete read');
          out.textContent = `Flash Reader · 0x${addr.toString(16).padStart(8, '0')} · position ${position}\n${bytes.join(' ')}`;
        });
      },
    });
  },
};
