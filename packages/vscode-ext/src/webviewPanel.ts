import * as vscode from 'vscode';
import { randomBytes } from 'node:crypto';
import type { HostMessage, RpcRequest, Frame } from '@boardecho/protocol';

function wireFrame(frame: Frame) {
  return { ...frame, rgb: { base64: Buffer.from(frame.rgb).toString('base64') } };
}
// A webview can disappear or navigate while a native request is completing.
async function deliver(view: vscode.Webview, message: unknown) {
  try {
    return await view.postMessage(message);
  } catch {
    return false;
  }
}
export class WorkbenchPanel {
  private panel?: vscode.WebviewPanel;
  constructor(
    private extensionUri: vscode.Uri,
    private dispatch: (req: RpcRequest) => Promise<unknown>,
    private onClosed?: () => void,
  ) {}
  post(message: HostMessage) {
    const view = this.panel?.webview;
    if (!view) return;
    const m =
      'type' in message && message.type === 'frame'
        ? { ...message, frame: wireFrame(message.frame) }
        : message;
    void deliver(view, m);
  }
  open() {
    if (this.panel) {
      this.panel.reveal();
      return;
    }
    const root = vscode.Uri.joinPath(this.extensionUri, 'dist', 'webview');
    const title = 'BoardEcho Circuit Workbench';
    const panel = vscode.window.createWebviewPanel(
      'boardecho.workbench',
      title,
      vscode.ViewColumn.Active,
      { enableScripts: true, retainContextWhenHidden: true, localResourceRoots: [root] },
    );
    this.panel = panel;
    panel.onDidDispose(() => {
      this.panel = undefined;
      this.onClosed?.();
    });
    const view = panel.webview,
      nonce = randomBytes(24).toString('base64');
    const uri = (name: string) => view.asWebviewUri(vscode.Uri.joinPath(root, name));
    view.onDidReceiveMessage(async (req: RpcRequest) => {
      if (
        !req ||
        !Number.isSafeInteger(req.id) ||
        typeof req.op !== 'string' ||
        !req.args ||
        typeof req.args !== 'object'
      )
        return;
      try {
        const result = await this.dispatch(req);
        await deliver(view, {
          id: req.id,
          result: req.op === 'frame' && result ? wireFrame(result as Frame) : result,
        });
      } catch (error) {
        await deliver(view, { id: req.id, error: String(error) });
      }
    });
    // Svelte Flow positions nodes using style attributes. Scripts run only with this panel's nonce.
    view.html = `<!doctype html><html lang="en"><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'nonce-${nonce}'; style-src ${view.cspSource}; style-src-attr 'unsafe-inline'; img-src ${view.cspSource} data:;">
<meta name="viewport" content="width=device-width, initial-scale=1">
<link rel="stylesheet" href="${uri('index.css')}"><title>${title}</title></head>
<body data-workbench="circuit"><div id="app"></div><script type="module" nonce="${nonce}" src="${uri('index.js')}"></script></body></html>`;
  }
  dispose() {
    this.panel?.dispose();
  }
}
