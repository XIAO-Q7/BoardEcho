import type {
  Board,
  BoardMeta,
  BoardPart,
  PartRuntimeView,
  Frame,
  Input,
  InspectRequest,
  Inspections,
} from '@boardecho/protocol';
export const names: Record<string, string> = {
  led: 'LED',
  button: 'Button',
  switch: 'Switch',
  ws2812: 'WS2812',
  st7789: 'ST7789',
  lan8742a: 'Ethernet PHY',
  mpu9250: 'MPU9250',
};
export const blank = (): Board => ({ parts: [], nets: [] });
export function merged(meta: BoardMeta, draft: Board): Board {
  const ref = draft.use_reference_board === false ? blank() : meta.reference_board;
  return {
    parts: [
      ...ref.parts.map((p) => ({
        ...p,
        params: { ...p.params, ...draft.parts.find((o) => o.id === p.id)?.params },
      })),
      ...draft.parts.filter((p) => !ref.parts.some((r) => r.id === p.id)),
    ],
    nets: [
      ...ref.nets.map((n) => ({
        ...(draft.nets.find((d) => n.pins.every((p) => d.pins.includes(p))) ?? n),
        locked: true,
      })),
      ...draft.nets.filter((d) => !ref.nets.some((n) => n.pins.every((p) => d.pins.includes(p)))),
    ],
  };
}
export function wire(meta: BoardMeta, draft: Board, a: string, b: string): Board {
  if (a === b) return draft;
  const nets = merged(meta, draft).nets.filter((n) => n.pins.includes(a) || n.pins.includes(b));
  if (nets.some((n) => n.pins.includes(a) && n.pins.includes(b))) return draft;
  const pins = [...new Set([...nets.flatMap((n) => n.pins), a, b])];
  return {
    ...draft,
    nets: [
      ...draft.nets.filter((n) => !n.pins.some((p) => pins.includes(p))),
      { pins, pull: nets.find((n) => n.locked)?.pull ?? nets[0]?.pull ?? 'none' },
    ],
  };
}
export function editPart(draft: Board, id: string, patch: Partial<BoardPart>) {
  const exists = draft.parts.some((p) => p.id === id);
  const parts = exists
    ? draft.parts.map((p) => (p.id === id ? { ...p, ...patch } : p))
    : [...draft.parts, { id, ...patch }];
  return { ...draft, parts };
}
export interface CanvasContext {
  buttons: import('./button-keys').ButtonHolds;
  binding(id: string): string | undefined;
  selectButton(id: string): void;
  pinMenu: (id: string, event: MouseEvent) => void;
  configure: (id: string) => void;
  live: (id: string) => PartRuntimeView['view'];
  frame: (id: string) => Frame | undefined;
  input: (i: Input) => void;
  inspect: <R extends InspectRequest>(r: R) => Promise<Inspections[R['kind']]>;
  generation: () => number | undefined;
}
export function download(name: string, data: unknown) {
  downloadBlob(name, new Blob([JSON.stringify(data, null, 2)], { type: 'application/json' }));
}
export function downloadBlob(name: string, blob: Blob) {
  const u = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = u;
  a.download = name;
  a.click();
  setTimeout(() => URL.revokeObjectURL(u), 1000);
}
export const hex = (v: number | undefined) =>
  v === undefined ? '—' : '0x' + v.toString(16).padStart(8, '0');
