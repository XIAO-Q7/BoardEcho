import {
  RpcHost,
  type CircuitDocument,
  type Esp32S3Settings,
  type Frame,
  type HostMessage,
  type RpcRequest,
  type Target,
} from '@boardecho/protocol';

declare function acquireVsCodeApi(): { postMessage(request: RpcRequest): void };
export const acquireTransport = () => acquireVsCodeApi();
type WireFrame = Omit<Frame, 'rgb'> & { rgb: { base64: string } };
function decode(frame: WireFrame): Frame {
  return { ...frame, rgb: Uint8Array.from(atob(frame.rgb.base64), (c) => c.charCodeAt(0)) };
}
export class VscodeWebviewHost extends RpcHost {
  private api = acquireVsCodeApi();
  constructor() {
    super({ mode: 'vscode', workspace: false, gdbServer: false, customBuild: false });
    window.addEventListener('message', this.message);
  }
  private message = (event: MessageEvent) => {
    const m = event.data;
    if (m?.type === 'frame') this.receive({ ...m, frame: decode(m.frame) });
    else this.receive(m as HostMessage);
  };
  protected send(req: RpcRequest) {
    this.api.postMessage(req);
  }
  override getFrame = async (part: string) => {
    const f = await this.rpc<WireFrame | null>('frame', { part });
    return f && decode(f);
  };
  ready = () => this.rpc<Target>('ready');
  circuit = (target: Target) => this.rpc<CircuitDocument | null>('read_circuit', { target });
  selectBoard = (target: Target) => this.rpc<void>('select_board', { target });
  setS3Setting = <K extends keyof Esp32S3Settings>(key: K, value: Esp32S3Settings[K]) =>
    this.rpc<void>('set_s3_setting', { key, value });
  loadFirmware = () => this.rpc<void>('load_firmware');
  startDebug = () => this.rpc<void>('start_debug');
  dispose() {
    window.removeEventListener('message', this.message);
    this.closed('Workbench closed');
  }
}
