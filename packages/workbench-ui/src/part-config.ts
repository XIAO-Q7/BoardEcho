import type { PartSchema, Scalar } from '@boardecho/protocol';

export type Params = Record<string, Scalar>;
export function defaults(schema: PartSchema): Params {
  return Object.fromEntries(Object.entries(schema.params).map(([k, v]) => [k, v.default]));
}
export function localError(schema: PartSchema, values: Params): string {
  for (const [k, s] of Object.entries(schema.params)) {
    const v = values[k],
      label = s.label ?? k;
    if (s.type === 'integer') {
      if (typeof v !== 'number' || !Number.isSafeInteger(v))
        return label + ' must be a whole, safely representable number.';
      if ((s.min !== undefined && v < s.min) || (s.max !== undefined && v > s.max))
        return label + ' is outside its allowed range (' + (s.min ?? '−∞') + ' to ' + (s.max ?? '∞') + ').';
      if (s.step && (v - (s.min ?? 0)) % s.step !== 0) return label + ' must use steps of ' + s.step + '.';
    }
    if (s.options && !s.options.includes(String(v))) return 'Choose a supported ' + label.toLowerCase() + '.';
  }
  if (schema.type === 'signal_generator' && values.wave !== 'dc') {
    const a = Number(values.amplitude_mv),
      offset = Number(values.offset_mv);
    if (offset < a || offset + a > 3300) return 'Offset ± peak amplitude must stay within 0–3300 mV.';
  }
  return '';
}
export function panelLayout(p: Params) {
  const width = Number(p.width ?? 240),
    height = Number(p.height ?? 240);
  const x = Number(p.col_offset ?? 0),
    y = Number(p.row_offset ?? 0);
  const landscape = width + x > 240;
  return { width, height, x, y, cols: landscape ? 320 : 240, rows: landscape ? 240 : 320 };
}
export function partSummary(kind: string, p: Params) {
  if (kind === 'ws2812') {
    const n = p.count ?? 1;
    return [
      n + (n === 1 ? ' LED' : ' LEDs'),
      p.cols && p.cols + ' cols',
      p.row_offset && 'row+' + p.row_offset,
      p.col_offset && 'col+' + p.col_offset,
      p.serpentine && 'zigzag',
      String(p.color_order ?? 'grb').toUpperCase(),
    ]
      .filter(Boolean)
      .join(' · ');
  }
  const { width, height, x, y } = panelLayout(p);
  return [
    width + '×' + height,
    (x || y) && 'off ' + x + ',' + y,
    p.mirror_x && 'Mirror X',
    p.mirror_y && 'Mirror Y',
    p.bgr_panel && 'BGR',
    p.ips && 'IPS',
  ]
    .filter(Boolean)
    .join(' · ');
}
