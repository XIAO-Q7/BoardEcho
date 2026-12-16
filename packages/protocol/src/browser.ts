import { PartPluginHost } from './part-plugins.js';
import { WASI, File, Directory, OpenFile, PreopenDirectory, ConsoleStdout } from '@bjorn3/browser_wasi_shim';
import { WasiKernelCore } from './core.js';
export class WasiKernelBrowser extends WasiKernelCore {
  private constructor(
    instance: WebAssembly.Instance,
    plugins: PartPluginHost,
    private files: Directory,
  ) {
    super(instance.exports, plugins);
  }
  static async create(base: URL, verify?: (name: string, response: Response) => Promise<void>) {
    const asset = async (name: string) => {
      const r = await fetch(new URL(name, base));
      if (!r.ok) throw Error(name + ': ' + r.status);
      if (verify) await verify(name, r.clone());
      return r;
    };
    const [wasm, arm, xtensa] = await Promise.all([
      asset('core.wasm').then((r) => r.arrayBuffer()),
      asset('processors.json').then((r) => r.json()),
      asset('esp32s3-processors.json').then((r) => r.json()),
    ]);
    const root = new Directory(new Map());
    for (const [path, encoded] of Object.entries({ ...arm, ...xtensa } as Record<string, string>)) {
      if (!/^Processors\/(?:ARM|xtensa)\/data\/languages\/[\w.]+$/.test(path))
        throw Error('Invalid processor asset');
      const names = path.split('/');
      let dir = root;
      for (const name of names.slice(0, -1)) {
        if (!dir.contents.has(name)) dir.contents.set(name, new Directory(new Map()));
        dir = dir.contents.get(name) as Directory;
      }
      dir.contents.set(names.at(-1)!, new File(Uint8Array.from(atob(encoded), (c) => c.charCodeAt(0))));
    }
    const wasi = new WASI(
      [],
      [],
      [
        new OpenFile(new File([])),
        ConsoleStdout.lineBuffered(console.debug),
        ConsoleStdout.lineBuffered(console.warn),
        new PreopenDirectory('.', root.contents),
      ],
    );
    let core: WasiKernelBrowser;
    const plugins = new PartPluginHost((op, args) => core.call(op, args));
    const { instance } = await WebAssembly.instantiate(wasm, {
      wasi_snapshot_preview1: wasi.wasiImport,
      ...plugins.imports(),
    });
    wasi.initialize(instance as Parameters<typeof wasi.initialize>[0]);
    return (core = new WasiKernelBrowser(instance, plugins, root));
  }
  writeFirmware(filename: string, bytes: Uint8Array) {
    if (!/^[\w-]+\.(elf|hex|bin)$/i.test(filename)) throw Error('Invalid firmware filename');
    this.files.contents.set(filename, new File(bytes));
  }
}
