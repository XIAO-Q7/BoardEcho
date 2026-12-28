import { checkFirmware, findSample } from '@boardecho/workbench-ui';
import type {
  Board,
  CircuitDocument,
  DescribeResponse,
  FlashMedia,
  LoadResponse,
  SpeedTarget,
  TranscriptBundle,
} from '@boardecho/protocol';
import { BrowserWorkerHost } from './hosts';

export interface ImageSource {
  name: string;
  sha256: string;
  sample?: string;
  bytes: Uint8Array;
}
export interface Draft {
  circuit: CircuitDocument;
  speed: SpeedTarget;
  source?: ImageSource;
  active?: LoadResponse;
}
export interface Experiment extends CircuitDocument {
  format: 'twinbench.experiment';
  version: 1 | 2;
  flash?: FlashMedia;
  kernel: string;
  speed: SpeedTarget;
  firmware: {
    name: string;
    sha256: string;
    sample?: string;
    base64?: string;
    address?: number;
    openeth?: boolean;
    boot_mode?: 'ram_elf' | 'ram_download';
  };
  transcript?: TranscriptBundle;
  bundledParts?: Record<string, string>;
}
const maxImage = 16 * 1024 * 1024;
export const maxDocument = 32 * 1024 * 1024;
const fingerprint = /^[0-9a-f]{64}$/;
async function kernelId() {
  const res = await fetch('kernel/kernel-manifest.json');
  if (!res.ok) throw Error('Kernel manifest not found. Check this installation.');
  const hash = (await res.json()).files?.['core.wasm']?.sha256;
  if (typeof hash !== 'string' || !fingerprint.test(hash)) throw Error('Invalid kernel manifest.');
  return hash;
}
function encode(bytes: Uint8Array) {
  let s = '';
  for (let i = 0; i < bytes.length; i += 16384) s += String.fromCharCode(...bytes.subarray(i, i + 16384));
  return btoa(s);
}
function validId(s: unknown) {
  return typeof s === 'string' && /^[A-Za-z_][A-Za-z0-9_]*$/.test(s) && !Object.hasOwn(Object.prototype, s);
}
function record(x: unknown): x is Record<string, unknown> {
  return !!x && typeof x === 'object' && !Array.isArray(x);
}
function checkDocument(doc: Experiment) {
  if (doc?.format !== 'twinbench.experiment' || (doc.version !== 1 && doc.version !== 2))
    throw Error('Choose a BoardEcho experiment v1 or v2 file, not a circuit or transcript.');
  if (
    doc.version === 1
      ? doc.flash !== undefined
      : !doc.flash ||
        doc.flash.format !== 'twinbench.flash' ||
        doc.flash.version !== 1 ||
        doc.transcript !== undefined ||
        doc.target === 'esp32s3'
  )
    throw Error('Flash changes require a v2 STM32 experiment without input recording.');
  const { target, board, layout, firmware: f, speed } = doc;
  if (!['stm32f429zi', 'stm32u585ci', 'stm32h563zi', 'esp32s3'].includes(target))
    throw Error('Only built-in targets are supported.');
  if (speed !== 'max' && ![0.01, 0.05, 0.1, 0.25, 0.5, 1, 2, 5, 10].includes(speed))
    throw Error('Invalid speed setting.');
  if (
    !record(f) ||
    typeof f.name !== 'string' ||
    !f.name ||
    typeof f.sha256 !== 'string' ||
    !fingerprint.test(f.sha256) ||
    (f.base64 !== undefined &&
      (typeof f.base64 !== 'string' || f.base64.length > Math.ceil(maxImage / 3) * 4)) ||
    (f.address !== undefined &&
      (!Number.isSafeInteger(f.address) || f.address < 0 || f.address > 0xffffffff)) ||
    (f.openeth !== undefined && typeof f.openeth !== 'boolean') ||
    (f.boot_mode !== undefined &&
      (target !== 'esp32s3' || !['ram_elf', 'ram_download'].includes(f.boot_mode)))
  )
    throw Error('Invalid firmware metadata.');
  if (f.sample !== undefined && findSample(f.sample)?.target !== target)
    throw Error('Unknown or mismatched built-in sample.');
  if (
    !Array.isArray(board?.parts) ||
    !Array.isArray(board?.nets) ||
    !record(layout) ||
    board.parts.some(
      (p) => !validId(p?.id) || p.id === 'mcu' || (p.type !== undefined && typeof p.type !== 'string'),
    ) ||
    board.nets.some((n) => !Array.isArray(n?.pins) || n.pins.some((p) => typeof p !== 'string')) ||
    Object.entries(layout).some(
      ([id, v]) =>
        !validId(id) ||
        !Number.isFinite(v?.x) ||
        !Number.isFinite(v?.y) ||
        (v.key !== undefined && typeof v.key !== 'string'),
    )
  )
    throw Error('Invalid circuit or layout.');
  if (
    doc.transcript !== undefined &&
    (!Array.isArray(doc.transcript?.inputs) || doc.transcript.format_version !== 1 || target === 'esp32s3')
  )
    throw Error('Unsupported input recording.');
}
export async function readExperiment(file: File) {
  if (file.size > maxDocument) throw Error('Experiment exceeds 32 MiB.');
  const doc = JSON.parse(await file.text()) as Experiment;
  checkDocument(doc);
  return doc;
}
function sameParts(a: unknown, b: Record<string, string> = {}) {
  if (a === undefined) return Object.keys(b).length === 0;
  return (
    record(a) &&
    Object.keys(a).length === Object.keys(b).length &&
    Object.entries(b).every(([id, sha]) => Object.hasOwn(a, id) && a[id] === sha)
  );
}
async function validated(host: BrowserWorkerHost, circuit: Experiment, save = false) {
  const desc: DescribeResponse = await host.describe();
  const { target, board } = circuit;
  const expected: Record<string, string> = {};
  for (const { type } of board.parts) {
    if (!type || desc.part_catalog.some((c) => !c.dynamic && c.type === type)) continue;
    const sha = desc.bundledParts?.[type];
    if (typeof sha !== 'string' || !fingerprint.test(sha))
      throw Error('External part modules cannot be restored from a file. Export the circuit separately.');
    expected[type] = sha;
  }
  if (save && Object.keys(expected).length) circuit.bundledParts = expected;
  if (!sameParts(circuit.bundledParts, expected))
    throw Error('Bundled part version mismatch. Use the original workbench build.');
  const result = await host.validateBoard(target, board);
  if (!result.ok) throw Error('Circuit: ' + result.errors.join('; '));
  return result.merged_board;
}
function checkTrace(t: TranscriptBundle, doc: Experiment, wiring: Board | null) {
  if (
    t.target !== doc.target ||
    t.firmware_sha256 !== doc.firmware.sha256 ||
    !sameParts(t.part_modules, doc.bundledParts) ||
    !wiring ||
    JSON.stringify(t.board) !== JSON.stringify(wiring)
  )
    throw Error(
      'Recording does not match this firmware and wiring. Apply the wiring and record again, or omit the recording.',
    );
}
export async function saveExperiment(
  host: BrowserWorkerHost,
  draft: Draft,
  embed: boolean,
  recording: boolean,
  includeFlash = false,
) {
  const point = host.lastState;
  if (includeFlash && (!point || point.state === 'Running' || recording))
    throw Error('Pause before saving Flash. Omit the input recording.');
  const { circuit, source, active, speed } = draft;
  if (!source || !active || active.target !== circuit.target)
    throw Error('Load a supported image in this browser first.');
  if (source.bytes.length > maxImage) throw Error('Experiment firmware limit: 16 MiB.');
  const { name, sha256, sample } = source;
  const doc: Experiment = {
    format: 'twinbench.experiment',
    version: includeFlash ? 2 : 1,
    kernel: await kernelId(),
    speed,
    ...circuit,
    firmware: {
      name,
      sha256,
      ...(sample ? { sample } : {}),
      ...('boot_mode' in active
        ? {
            openeth: active.openeth,
            ...(active.boot_mode === 'ram_download' ? { boot_mode: active.boot_mode } : {}),
          }
        : active.format === 'bin'
          ? { address: active.load_addr }
          : {}),
      ...(embed ? { base64: encode(source.bytes) } : {}),
    },
  };
  const wiring = await validated(host, doc, true);
  if (includeFlash && point) doc.flash = await host.exportFlash(point);
  if (recording) {
    const trace = await host.exportTranscript();
    checkTrace(trace, doc, wiring);
    doc.transcript = trace;
  }
  checkDocument(doc);
  if (new Blob([JSON.stringify(doc, null, 2)]).size > maxDocument)
    throw Error('Experiment exceeds 32 MiB. Omit the firmware or input recording.');
  if (host.lastLoad !== active) throw Error('Firmware changed. Try again.');
  return doc;
}
async function firmwareBytes(doc: Experiment, local?: File) {
  const f = doc.firmware;
  if (f.base64 !== undefined) return Uint8Array.from(atob(f.base64), (c) => c.charCodeAt(0));
  if (f.sample) {
    const sample = findSample(f.sample);
    if (!sample || sample.target !== doc.target) throw Error('Unsupported sample.');
    const response = await fetch(`samples/${sample.id}.elf`);
    if (!response.ok) throw Error('Bundled sample not found.');
    return new Uint8Array(await response.arrayBuffer());
  }
  if (!local || local.size > maxImage) throw Error('Choose the original firmware, up to 16 MiB.');
  return new Uint8Array(await local.arrayBuffer());
}
// Stage a completely separate worker. Never send paths, plugins or an imported
// load request to a workspace. A rejected file must leave the current board intact.
export async function restoreExperiment(doc: Experiment, local?: File) {
  checkDocument(doc);
  if (doc.kernel !== (await kernelId()))
    throw Error('Different kernel build. Use the same workbench version.');
  const { firmware: f, target, board, layout } = doc;
  const bytes = await firmwareBytes(doc, local);
  if (bytes.length > maxImage) throw Error('Firmware exceeds 16 MiB.');
  const esp = target === 'esp32s3';
  checkFirmware(bytes, f.name, esp);
  const base64 = encode(bytes);
  const host = new BrowserWorkerHost();
  try {
    const wiring = await validated(host, doc);
    const loaded = await host.load(
      esp
        ? { target, board, boot_mode: f.boot_mode ?? 'ram_elf', openeth: f.openeth, elf: { base64 } }
        : { target, board, load_addr: f.address, firmware_base64: base64 },
    );
    const hash = 'boot_mode' in loaded ? loaded.elf_sha256 : loaded.firmware_sha256;
    if (hash !== f.sha256) throw Error('Firmware SHA-256 mismatch. Choose the original, unmodified file.');
    if (doc.flash) {
      if (!host.lastState) throw Error('Missing Flash restore point.');
      await host.applyFlash(host.lastState, { action: 'restore', media: doc.flash });
    }
    if (doc.transcript) {
      checkTrace(doc.transcript, doc, wiring);
      await host.loadTranscript(doc.transcript);
    }
    await host.setSpeed(doc.speed);
    if (host.lastState?.position !== 0 || host.lastState.state === 'Running')
      throw Error('Expected a stopped board at position zero.');
    host.restored = { target, board, layout };
    return { host, image: { name: f.name, sha256: hash, sample: f.sample, bytes } };
  } catch (e) {
    host.dispose();
    throw e;
  }
}
