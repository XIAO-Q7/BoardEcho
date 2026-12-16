import { existsSync, readFileSync } from 'node:fs';
import { applyEdits, modify, parse, type ParseError } from 'jsonc-parser';
import type { Workspace } from '@boardecho/protocol/workspace';

export const debugName = 'BoardEcho (Cortex-Debug)';
export function debugConfig(executable: string, endpoint: string) {
  return {
    name: debugName,
    type: 'cortex-debug',
    request: 'attach',
    servertype: 'external',
    gdbTarget: endpoint,
    executable,
    cwd: '${workspaceFolder}',
    runToEntryPoint: 'main',
    svdFile: '',
  };
}
export const esp32s3DebugName = 'BoardEcho (ESP32-S3 GDB)';
export function esp32s3DebugConfig(executable: string, endpoint: string) {
  return {
    name: esp32s3DebugName,
    type: 'cppdbg',
    request: 'launch',
    program: executable,
    cwd: '${workspaceFolder}',
    MIMode: 'gdb',
    miDebuggerPath: 'xtensa-esp32s3-elf-gdb',
    miDebuggerServerAddress: endpoint,
    setupCommands: [{ text: 'set remotetimeout 30' }],
    // The RAM ELF is already loaded and stopped on the remote target.
    launchCompleteCommand: 'None',
  };
}
export function mergeLaunch(
  ws: Workspace,
  entry: ReturnType<typeof debugConfig | typeof esp32s3DebugConfig>,
) {
  const rel = '.vscode/launch.json',
    path = ws.path(rel);
  const text = existsSync(path)
    ? readFileSync(path, 'utf8')
    : '{\n  "version": "0.2.0",\n  "configurations": []\n}\n';
  // The BOM is an encoding marker, not part of the JSONC document or its edit offsets.
  const bom = text.startsWith('\uFEFF') ? '\uFEFF' : '';
  const source = text.slice(bom.length);
  const errors: ParseError[] = [];
  const doc = parse(source, errors, { allowTrailingComma: true });
  if (
    errors.length ||
    !doc ||
    typeof doc !== 'object' ||
    Array.isArray(doc) ||
    (doc.configurations !== undefined && !Array.isArray(doc.configurations))
  )
    throw Error('Invalid .vscode/launch.json; no changes written.');
  const index = doc.configurations?.findIndex((c: { name?: string }) => c?.name === entry.name) ?? -1;
  const edits = modify(
    source,
    doc.configurations ? ['configurations', index] : ['configurations'],
    doc.configurations ? entry : [entry],
    { formattingOptions: { insertSpaces: true, tabSize: 2 } },
  );
  ws.atomic(rel, bom + applyEdits(source, edits));
}
