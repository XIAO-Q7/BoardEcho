import { PartPluginHost } from './part-plugins.js';
import { instantiateMemoryWasi } from './memory-wasi.js';
import { WasiKernelCore } from './core.js';
export class WasiKernelBrowser extends WasiKernelCore {
  private constructor(
    instance: WebAssembly.Instance,
    plugins: PartPluginHost,
    readonly writeFirmware: (filename: string, bytes: Uint8Array) => void,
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
    let core: WasiKernelBrowser;
    const plugins = new PartPluginHost((op, args) => core.call(op, args));
    const { instance, writeFirmware } = await instantiateMemoryWasi(wasm, arm, xtensa, plugins);
    return (core = new WasiKernelBrowser(instance, plugins, writeFirmware));
  }
}
