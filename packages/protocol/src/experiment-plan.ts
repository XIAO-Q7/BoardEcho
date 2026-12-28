import type { BuiltInTarget, CircuitDelta, Scalar } from './types.js';
import type { DigitalLevel } from './signals.js';

export type ExperimentStep =
  | { op: 'at'; position: number }
  | { op: 'atUs'; us: number; until: number }
  | {
      op: 'input';
      input:
        | { kind: 'press' | 'switch'; part: string; value: boolean }
        | { kind: 'part_input'; part: string; key: string; value?: Scalar }
        | { kind: 'uart_rx'; component: string; timing: 'frame' | 'burst'; text: string };
    }
  | { op: 'memory'; address: number; hex: string; core?: 0 | 1 }
  | { op: 'register'; name: string; equals: number; core?: 0 | 1 }
  | { op: 'pin'; pin: string; equals: DigitalLevel }
  | { op: 'waitUart'; port: string; text: string; until: number; poll?: number }
  | { op: 'part'; part: string; field: string; equals: Scalar }
  | { op: 'edges'; pin: string; from: number; equals: DigitalLevel[] };
export interface ExperimentPlan {
  version: 1;
  target: BuiltInTarget;
  firmwareSha256?: string;
  partSha256?: string[];
  board?: CircuitDelta;
  steps: ExperimentStep[];
}

function fields(value: object, keys: string) {
  if (
    !value ||
    typeof value !== 'object' ||
    Array.isArray(value) ||
    Object.keys(value).some((k) => !keys.split(' ').includes(k))
  )
    throw Error(`Expected only: ${keys}`);
}
function requireField(ok: boolean, field: string) {
  if (!ok) throw Error(`Invalid experiment ${field}`);
}
const name = (s: unknown) => typeof s === 'string' && !!s && s.length <= 64;
const position = (n: number) => Number.isSafeInteger(n) && n >= 0 && n <= 10_000_000_000;
export function validateExperiment(plan: ExperimentPlan, bytes: Uint8Array, slice: number) {
  fields(plan, 'version target firmwareSha256 partSha256 board steps');
  if (plan.partSha256 !== undefined)
    requireField(
      Array.isArray(plan.partSha256) &&
        plan.partSha256.length > 0 &&
        plan.partSha256.every(
          (h, i, list) => typeof h === 'string' && /^[a-f0-9]{64}$/.test(h) && (!i || list[i - 1] < h),
        ),
      'sorted part hashes',
    );
  const s3 = plan.target === 'esp32s3';
  requireField(
    plan.version === 1 && ['stm32f429zi', 'stm32u585ci', 'stm32h563zi', 'esp32s3'].includes(plan.target),
    'version or target',
  );
  requireField(
    bytes instanceof Uint8Array && bytes.length > 0 && bytes.length <= 16 * 1024 * 1024,
    'firmware (1 byte to 16 MiB)',
  );
  requireField(
    plan.firmwareSha256 === undefined ||
      (typeof plan.firmwareSha256 === 'string' && /^[a-f0-9]{64}$/.test(plan.firmwareSha256)),
    'firmwareSha256',
  );
  requireField(position(slice) && slice >= 1 && slice <= 1000000, 'slice');
  if (plan.board !== undefined) {
    fields(plan.board, 'parts nets use_reference_board');
    const { parts, nets, use_reference_board: ref } = plan.board;
    requireField(
      (ref === undefined || typeof ref === 'boolean') &&
        (parts === undefined || Array.isArray(parts)) &&
        (nets === undefined || Array.isArray(nets)),
      'board',
    );
    for (const part of parts ?? []) fields(part, 'id type params locked remove');
    for (const net of nets ?? []) fields(net, 'pins pull locked');
  }
  requireField(Array.isArray(plan.steps) && plan.steps.length > 0 && plan.steps.length <= 1024, 'steps');
  const pins = new Set<string>();
  let checked = false;
  for (const step of plan.steps) {
    switch (step?.op) {
      case 'at':
        fields(step, 'op position');
        requireField(position(step.position), 'position');
        checked = false;
        break;
      case 'atUs':
        fields(step, 'op us until');
        requireField(position(step.us) && position(step.until), 'microsecond fence');
        checked = false;
        break;
      case 'register':
      case 'memory': {
        requireField(step.core === undefined || step.core === 0 || (s3 && step.core === 1), 'core');
        if (step.op === 'register') {
          fields(step, 'op name core equals');
          requireField(name(step.name) && Number.isSafeInteger(step.equals), 'register assertion');
        } else {
          fields(step, 'op address core hex');
          requireField(
            position(step.address) &&
              typeof step.hex === 'string' &&
              step.hex.length <= 8192 &&
              /^(?:[a-fA-F0-9]{2})+$/.test(step.hex) &&
              step.address + step.hex.length / 2 <= 2 ** 32,
            'memory assertion',
          );
        }
        checked = true;
        break;
      }
      case 'pin':
        fields(step, 'op pin equals');
        requireField(
          name(step.pin) && ['low', 'high', 'floating', 'conflict'].includes(step.equals),
          'pin assertion',
        );
        pins.add(step.pin);
        checked = true;
        break;
      case 'input': {
        fields(step, 'op input');
        const a = step.input;
        if (a?.kind === 'uart_rx') {
          fields(a, 'kind component text timing');
          requireField(
            !s3 &&
              name(a.component) &&
              typeof a.text === 'string' &&
              a.text.length > 0 &&
              new TextEncoder().encode(a.text).length <= 4096 &&
              ['frame', 'burst'].includes(a.timing),
            'STM32 UART input',
          );
        } else if (a?.kind === 'part_input') {
          fields(a, 'kind part key value');
          requireField(
            name(a.part) &&
              name(a.key) &&
              (a.value === undefined ||
                typeof a.value === 'boolean' ||
                typeof a.value === 'string' ||
                Number.isFinite(a.value)),
            'part control',
          );
        } else {
          fields(a, 'kind part value');
          requireField(
            ['press', 'switch'].includes(a.kind) && name(a.part) && typeof a.value === 'boolean',
            'part input',
          );
        }
        checked = false;
        break;
      }
      case 'waitUart':
        fields(step, 'op port text until poll');
        requireField(
          name(step.port) &&
            typeof step.text === 'string' &&
            step.text.length > 0 &&
            step.text.length <= 4096 &&
            position(step.until) &&
            (step.poll === undefined || (position(step.poll) && step.poll >= 1 && step.poll <= 1000000)),
          'UART wait',
        );
        checked = true;
        break;
      case 'part':
        fields(step, 'op part field equals');
        requireField(
          name(step.part) &&
            name(step.field) &&
            (typeof step.equals === 'string' ||
              typeof step.equals === 'boolean' ||
              Number.isFinite(step.equals)),
          'part assertion',
        );
        checked = true;
        break;
      case 'edges':
        fields(step, 'op pin from equals');
        requireField(
          name(step.pin) &&
            position(step.from) &&
            Array.isArray(step.equals) &&
            step.equals.every((v) => ['low', 'high', 'floating', 'conflict'].includes(v)),
          'edge assertion',
        );
        pins.add(step.pin);
        checked = true;
        break;
      default:
        throw Error('Unknown experiment operation');
    }
  }
  requireField(checked, 'ending: finish with a check');
  requireField(pins.size <= 16, 'pin count');
  return [...pins];
}
