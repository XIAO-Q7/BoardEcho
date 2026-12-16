import * as vscode from 'vscode';
import { existsSync } from 'node:fs';
import { join, relative, resolve, sep } from 'node:path';
import type { Esp32S3Settings, HostMessage, Target } from '@boardecho/protocol';
import { Controller } from './controller';
import { WorkbenchPanel } from './webviewPanel';
import { debugConfig, debugName, esp32s3DebugConfig, esp32s3DebugName, mergeLaunch } from './debug';

let shutdown: (() => Promise<void>) | undefined;
export function activate(context: vscode.ExtensionContext) {
  const folder = vscode.workspace.workspaceFolders?.[0];
  const settings = () => vscode.workspace.getConfiguration('boardecho', folder?.uri);
  // Read explicitly configured legacy keys, never copy or write them back.
  function configured<T>(key: string) {
    for (const section of ['boardecho', 'twinbench']) {
      const v = vscode.workspace.getConfiguration(section, folder?.uri).inspect<T>(key);
      const value = v?.workspaceFolderValue ?? v?.workspaceValue ?? v?.globalValue;
      if (value !== undefined) return value;
    }
  }
  const port = () => configured<number>('gdbPort') ?? 3333;
  const defaultBoard = configured<Target>('defaultBoard') ?? 'stm32f429zi';
  let runtime: Promise<Controller> | undefined, active: Controller | undefined;
  let target = defaultBoard,
    state = 'Empty',
    endpoint: string | undefined;
  const status = vscode.window.createStatusBarItem(vscode.StatusBarAlignment.Left);
  status.command = 'boardecho.openWorkbench';
  function update() {
    const text = `$(circuit-board) ${target.toUpperCase()} · ${state} · GDB ${endpoint ?? 'off'}`;
    if (status.text !== text) status.text = text;
  }
  function publish(m: HostMessage) {
    if ('type' in m) {
      if (m.type === 'state') {
        state = m.state.gdb_running ? 'GDB Running' : m.state.state;
        target = m.target;
      }
      if (m.type === 'loaded' && 'boot_mode' in m.load) {
        target = m.load.target;
        state = 'Paused';
        update();
      }
      if (m.type === 'capabilities') endpoint = m.capabilities.gdbEndpoint;
      if (m.type === 'state' || m.type === 'capabilities') update();
    }
    panel.post(m);
  }
  const report = (e: unknown) => {
    void vscode.window.showErrorMessage('BoardEcho: ' + (e instanceof Error ? e.message : String(e)));
  };
  function controller(): Promise<Controller> {
    return (runtime ??= Controller.create(
      join(context.extensionUri.fsPath, 'dist', 'kernel'),
      folder?.uri.fsPath,
      defaultBoard,
      (defaults) => ({
        executionMode:
          configured<Esp32S3Settings['executionMode']>('esp32s3.executionMode') ?? defaults?.executionMode ?? 'fast',
        openeth: configured<boolean>('esp32s3.openeth') ?? defaults?.openeth ?? false,
      }),
      publish,
    )
      .then((c) => {
        active = c;
        target = c.target;
        try {
          const file = c.configuredFirmware();
          if (file && existsSync(file)) c.loadFile(file);
        } catch (e) {
          report(e);
        }
        update();
        return c;
      })
      .catch((e) => {
        runtime = undefined;
        throw e;
      }));
  }
  const pick = async (c: Controller, elfOnly = false, target = c.target) => {
    elfOnly ||= c.isS3(target);
    const files = await vscode.window.showOpenDialog({
      canSelectMany: false,
      defaultUri: folder?.uri,
      openLabel: elfOnly ? 'Load ELF for source debugging' : 'Load firmware',
      filters: { Firmware: elfOnly ? ['elf'] : ['elf', 'hex', 'bin'] },
    });
    if (!files?.length) return false;
    c.loadFile(files[0].fsPath, target, true);
    return true;
  };
  async function configuration(c: Controller, workspacePath = false) {
    if (!c.firmware?.toLowerCase().endsWith('.elf') && !(await pick(c, true))) return;
    await c.server(port());
    const file = workspacePath
      ? '${workspaceFolder}/' + relative(c.workspace!.root, c.firmware!).split(sep).join('/')
      : c.firmware!;
    return (c.isS3() ? esp32s3DebugConfig : debugConfig)(file, c.capabilities.gdbEndpoint!);
  }
  const panel = new WorkbenchPanel(
    context.extensionUri,
    async (req) => {
      if (req.op === 'start_debug' || req.op === 'load_firmware')
        return vscode.commands.executeCommand(
          req.op === 'start_debug' ? 'boardecho.startDebug' : 'boardecho.loadFirmware',
        );
      const c = await controller();
      if (req.op === 'set_s3_setting') {
        const { key, value } = req.args;
        if (
          !c.isS3() ||
          !(
            (key === 'executionMode' &&
              (value === 'fast' || value === 'relaxed' || value === 'scalar' || value === 'bounded_batch')) ||
            (key === 'openeth' && typeof value === 'boolean')
          )
        )
          throw Error('Invalid ESP32-S3 setting');
        await settings().update('esp32s3.' + key, value, !folder);
        return;
      }
      if (req.op === 'select_board' && c.firmware) {
        const t = req.args.target;
        if (typeof t === 'string' && c.isS3(t) !== c.isS3()) {
          // Firmware cannot be reused across instruction sets.
          if (!(await pick(c, c.isS3(t), t))) throw Error('Board change cancelled.');
          return;
        }
      }
      const result = c.dispatch(req);
      if (req.op === 'select_board') {
        target = c.target;
        update();
      }
      return result;
    },
    () => active?.session.releaseSignals(),
  );
  const owned: vscode.Disposable[] = [panel, status];
  owned.push(
    vscode.workspace.onDidChangeConfiguration((e) => {
      if (!active || !['boardecho.esp32s3', 'twinbench.esp32s3'].some((key) => e.affectsConfiguration(key, folder?.uri))) return;
      publish({ type: 'capabilities', capabilities: active.capabilities });
      if (active.isS3() && active.firmware) {
        try {
          active.reload(active.firmware);
        } catch (e) {
          report(e);
        }
      }
    }),
  );
  function command(name: string, action: (c: Controller) => Promise<unknown>) {
    owned.push(
      vscode.commands.registerCommand('boardecho.' + name, async () => {
        try {
          return await action(await controller());
        } catch (e) {
          report(e);
        }
      }),
    );
  }
  let firstOpen = true;
  command('openWorkbench', async (c) => {
    panel.open();
    if (firstOpen) {
      firstOpen = false;
      await c.server(port());
    }
  });
  command('loadFirmware', (c) => pick(c));
  command('toggleGdbServer', async (c) => {
    firstOpen = false;
    await c.server(port(), true);
  });
  command('startDebug', async (c) => {
    const config = await configuration(c);
    if (!config) return;
    const s3 = 'program' in config;
    const adapter = s3 ? 'C/C++' : 'Cortex-Debug';
    const id = s3 ? 'ms-vscode.cpptools' : 'marus25.cortex-debug';
    if (!vscode.extensions.getExtension(id)) {
      const search = 'Find ' + adapter,
        copy = 'Copy GDB command';
      const answer = await vscode.window.showInformationMessage(
        `Install ${adapter} to attach in VS Code, or connect with ${s3 ? config.miDebuggerPath : 'arm-none-eabi-gdb'}.`,
        search,
        copy,
      );
      if (answer === search) await vscode.commands.executeCommand('workbench.extensions.search', '@id:' + id);
      if (answer === copy)
        await vscode.env.clipboard.writeText(
          'target remote ' + (s3 ? config.miDebuggerServerAddress : config.gdbTarget),
        );
      return;
    }
    return vscode.debug.startDebugging(folder, config);
  });
  command('generateLaunchConfig', async (c) => {
    if (!c.workspace) throw Error('Open a workspace folder to generate launch.json.');
    const config = await configuration(c, true);
    if (!config) return;
    mergeLaunch(c.workspace, config);
    void vscode.window.showInformationMessage('BoardEcho configuration saved to .vscode/launch.json.');
  });
  // F5 must start the runtime too; an automatically assigned port can change between sessions.
  for (const type of ['cortex-debug', 'cppdbg']) {
    owned.push(
      vscode.debug.registerDebugConfigurationProvider(type, {
        async resolveDebugConfigurationWithSubstitutedVariables(f, config) {
          const s3 = type === 'cppdbg';
          if (
            s3
              ? config.name !== esp32s3DebugName
              : config.name !== debugName || config.servertype !== 'external'
          )
            return config;
          try {
            if (f && f.uri.fsPath !== folder?.uri.fsPath)
              throw Error('Open the BoardEcho project as the first workspace folder.');
            const c = await controller();
            const file = resolve(f?.uri.fsPath ?? '.', s3 ? config.program : config.executable);
            if (!s3 && c.isS3()) throw Error('Select an STM32 board for Cortex-Debug.');
            const target = s3 && !c.isS3() ? 'esp32s3' : c.target;
            if (c.firmware !== file || c.target !== target) c.loadFile(file, target);
            await c.server(port());
            return { ...config, [s3 ? 'miDebuggerServerAddress' : 'gdbTarget']: c.capabilities.gdbEndpoint };
          } catch (e) {
            report(e);
            return undefined;
          }
        },
      }),
    );
  }
  let timer: ReturnType<typeof setTimeout> | undefined;
  if (folder) {
    const watcher = vscode.workspace.createFileSystemWatcher(
      new vscode.RelativePattern(folder, '**/*.{elf,hex,bin,ELF,HEX,BIN}'),
    );
    const changed = (uri: vscode.Uri) => {
      try {
        if (
          !active ||
          !(configured<boolean>('autoReloadFirmware') ?? true) ||
          uri.fsPath !== (active.firmware ?? active.configuredFirmware())
        )
          return;
        clearTimeout(timer);
        timer = setTimeout(() => {
          try {
            active?.reload(uri.fsPath);
          } catch (e) {
            report(e);
          }
        }, 100);
      } catch (e) {
        report(e);
      }
    };
    owned.push(watcher, watcher.onDidCreate(changed), watcher.onDidChange(changed));
  }
  update();
  status.show();
  const dispose = vscode.Disposable.from(...owned);
  context.subscriptions.push(dispose);
  shutdown = async () => {
    clearTimeout(timer);
    dispose.dispose();
    await (await runtime)?.dispose();
  };
}
export async function deactivate() {
  const stop = shutdown;
  shutdown = undefined;
  await stop?.();
}
