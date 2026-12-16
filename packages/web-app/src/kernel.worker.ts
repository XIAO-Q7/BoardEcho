import { WasiKernelBrowser } from '@boardecho/protocol/browser';
import { KernelSession, type RpcRequest } from '@boardecho/protocol';
let session: Promise<KernelSession>;
const bundledParts: Record<string, string> = {};
onmessage = async ({ data }: { data: RpcRequest & { base?: string } }) => {
  if (data.base) {
    session = WasiKernelBrowser.create(new URL(data.base)).then(async (core) => {
      const active = new KernelSession(core, (event) => postMessage(event));
      // Same public ABI as user modules. Don't break the rest of the workbench
      // on origins without Web Crypto or when an optional asset is unavailable.
      if (globalThis.crypto?.subtle) {
        const assets = [
          new URL('../../../part-sdk/devices/lcd1602.part.wasm', import.meta.url),
          new URL('../../../part-sdk/devices/bme280.part.wasm', import.meta.url),
        ];
        for (const url of assets) {
          try {
            const r = await fetch(url);
            if (!r.ok) throw Error(`HTTP ${r.status}`);
            const bytes = new Uint8Array(await r.arrayBuffer());
            const { part } = await active.registerPartPlugin(bytes, url.pathname.split('/').pop());
            bundledParts[part.type] = Array.from(
              new Uint8Array(await crypto.subtle.digest('SHA-256', bytes)),
              (n) => n.toString(16).padStart(2, '0'),
            ).join('');
          } catch (error) {
            console.warn('Bundled part unavailable:', url.pathname, error);
          }
        }
      }
      return active;
    });
    session.catch((e) => postMessage({ type: 'error', error: String(e) }));
    return;
  }
  try {
    const active = await session;
    if (data.op === 'save_circuit') {
      const { target, board } = data.args as {
        target: import('@boardecho/protocol').Target;
        board: import('@boardecho/protocol').CircuitDelta;
      };
      const valid = active.core.call<import('@boardecho/protocol').ValidateBoardResponse>('validate_board', {
        target,
        board,
        use_reference_board: board.use_reference_board ?? true,
      });
      if (!valid.ok) throw Error(valid.errors.join('; '));
      active.stageCircuit(target, board);
      postMessage({ id: data.id });
      return;
    }
    const result = await active.dispatch(data.op, data.args);
    if (data.op === 'describe' && result && typeof result === 'object')
      Object.assign(result, { bundledParts });
    if (data.op === 'unregister_part_plugin') delete bundledParts[String((data.args as { id: string }).id)];
    postMessage({ id: data.id, result });
  } catch (e) {
    postMessage({ id: data.id, error: (e as Error).message });
  }
};
