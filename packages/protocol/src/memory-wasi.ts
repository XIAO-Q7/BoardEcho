import { WASI, File, Directory, OpenFile, PreopenDirectory, ConsoleStdout } from '@bjorn3/browser_wasi_shim';
import type { PartPluginHost } from './part-plugins.js';

// Some WASI hosts (notably Node on Windows) don't implement fd_readdir.
// The kernel still enumerates and checks the complete Xtensa resource set.
export async function instantiateMemoryWasi(
  wasm: BufferSource,
  arm: Record<string, string>,
  xtensa: Record<string, string>,
  plugins: PartPluginHost,
) {
  const root = new Directory(new Map());
  for (const [arch, assets] of [
    ['ARM', arm],
    ['xtensa', xtensa],
  ] as const) {
    const prefix = `Processors/${arch}/data/languages/`;
    for (const [path, encoded] of Object.entries(assets)) {
      if (!path.startsWith(prefix) || !/^[\w-][\w.-]*$/.test(path.slice(prefix.length)))
        throw Error('Invalid processor asset');
      const names = path.split('/');
      let dir = root;
      for (const name of names.slice(0, -1)) {
        if (!dir.contents.has(name)) dir.contents.set(name, new Directory(new Map()));
        dir = dir.contents.get(name) as Directory;
      }
      dir.contents.set(names.at(-1)!, new File(Uint8Array.from(atob(encoded), (c) => c.charCodeAt(0))));
    }
  }
  const wasi = new WASI(
    [],
    [],
    [
      new OpenFile(new File([])),
      // Node CLI and MCP reserve stdout for protocol messages.
      ConsoleStdout.lineBuffered(console.warn),
      ConsoleStdout.lineBuffered(console.warn),
      new PreopenDirectory('.', root.contents),
    ],
    { debug: false },
  );
  const { instance } = await WebAssembly.instantiate(wasm, {
    wasi_snapshot_preview1: wasi.wasiImport,
    ...plugins.imports(),
  });
  wasi.initialize(instance as Parameters<typeof wasi.initialize>[0]);
  return {
    instance,
    writeFirmware(filename: string, bytes: Uint8Array) {
      if (!/^[\w-]+\.(elf|hex|bin)$/i.test(filename)) throw Error('Invalid firmware filename');
      root.contents.set(filename, new File(bytes));
    },
  };
}
