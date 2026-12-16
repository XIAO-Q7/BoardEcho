import { PartPluginHost } from './part-plugins.js';
import { WASI } from 'node:wasi';
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { WasiKernelCore } from './core.js';
import { instantiateMemoryWasi } from './memory-wasi.js';
import { GdbRspTcpBridge } from './gdb.js';
export { GdbRspTcpBridge };
export class WasiKernelNode extends WasiKernelCore {
  private bridge?: GdbRspTcpBridge;
  private constructor(
    instance: WebAssembly.Instance,
    plugins: PartPluginHost,
    private root: string | ((filename: string, bytes: Uint8Array) => void),
  ) {
    super(instance.exports, plugins);
  }
  static async create(vendor = defaultVendor()) {
    let core: WasiKernelNode;
    const plugins = new PartPluginHost((op, args) => core.call(op, args));
    if (process.platform === 'win32') {
      // Windows uvwasi returns ENOSYS for directory enumeration. Use the same
      // per-session filesystem as the browser, never skip resource validation.
      const [wasm, arm, xtensa] = await Promise.all([
        readFile(join(vendor, 'core.wasm')),
        readFile(join(vendor, 'processors.json'), 'utf8'),
        readFile(join(vendor, 'esp32s3-processors.json'), 'utf8'),
      ]);
      const memory = await instantiateMemoryWasi(wasm, JSON.parse(arm), JSON.parse(xtensa), plugins);
      return (core = new WasiKernelNode(memory.instance, plugins, memory.writeFirmware));
    }
    const root = await prepareProcessors(vendor);
    try {
      const wasi = new WASI({ version: 'preview1', preopens: { '.': root } });
      const { instance } = await WebAssembly.instantiate(await readFile(join(vendor, 'core.wasm')), {
        ...wasi.getImportObject(),
        ...plugins.imports(),
      } as WebAssembly.Imports);
      wasi.initialize(instance);
      return (core = new WasiKernelNode(instance, plugins, root));
    } catch (e) {
      await rm(root, { recursive: true, force: true });
      throw e;
    }
  }
  static async prepare(vendor: string) {
    const root = await mkdtemp(join(tmpdir(), 'boardecho-kernel-'));
    try {
      for (const [file, arch] of [
        ['processors.json', 'ARM'],
        ['esp32s3-processors.json', 'xtensa'],
      ]) {
        const entries: Record<string, string> = JSON.parse(await readFile(join(vendor, file), 'utf8'));
        const prefix = `Processors/${arch}/data/languages/`;
        for (const [p, b64] of Object.entries(entries)) {
          if (!p.startsWith(prefix) || !/^[\w-][\w.-]*$/.test(p.slice(prefix.length)))
            throw Error('Invalid processor asset');
          await mkdir(dirname(join(root, p)), { recursive: true });
          await writeFile(join(root, p), Buffer.from(b64, 'base64'));
        }
      }
      return root;
    } catch (e) {
      await rm(root, { recursive: true, force: true });
      throw e;
    }
  }
  async writeFirmware(filename: string, bytes: Uint8Array) {
    if (!/^[\w-]+\.(elf|hex|bin)$/i.test(filename)) throw Error('Invalid firmware filename');
    if (typeof this.root === 'string') await writeFile(join(this.root, filename), bytes);
    else this.root(filename, bytes);
    return filename;
  }
  async startGdbTcpServer(port = 3333, host = '127.0.0.1') {
    if (this.bridge) throw Error('GDB already started');
    this.bridge = await new GdbRspTcpBridge(this).listen(port, host);
    return this.bridge;
  }
  async dispose() {
    await this.bridge?.close();
    if (typeof this.root === 'string') await rm(this.root, { recursive: true, force: true });
  }
}
// The CommonJS extension supplies its installed asset directory explicitly and
// has no import.meta.url. Only resolve this fallback for standalone Node hosts.
const defaultVendor = () => fileURLToPath(new URL('../../../vendor/kernel/', import.meta.url));
export const prepareProcessors = (vendor = defaultVendor()) => WasiKernelNode.prepare(vendor);
