import type { FaultRecord, SerialPortStatus } from '@boardecho/protocol';

export const address = (n: number) => '0x' + n.toString(16).padStart(8, '0').toUpperCase();
const names: Record<number, string> = { 3: 'HardFault', 4: 'MemManage', 5: 'BusFault', 6: 'UsageFault' };
export function faultTitle(f: FaultRecord) {
  return f.cause === f.target ? names[f.target] : `${names[f.cause]} → ${names[f.target]}`;
}
const faults: [number, string][] = [
  [0, 'Instruction access denied'],
  [1, 'Data access denied'],
  [3, 'Exception return: unstacking failed'],
  [4, 'Exception entry: stacking failed'],
  [5, 'Lazy FP stacking failed'],
  [8, 'Instruction bus error'],
  [9, 'Precise data bus error'],
  [10, 'Imprecise data bus error'],
  [11, 'Bus error on unstacking'],
  [12, 'Bus error on stacking'],
  [13, 'Bus error during lazy FP restore'],
  [16, 'Undefined instruction'],
  [17, 'Invalid execution state'],
  [18, 'Invalid exception return'],
  [19, 'Coprocessor unavailable'],
  [20, 'Stack limit exceeded'],
  [24, 'Unaligned access'],
  [25, 'Division by zero'],
];
export function faultReason(f: FaultRecord) {
  // Sticky CFSR bits may be from a previous handler. Only label this dispatch.
  const notes = faults.filter(([bit]) => f.flags & (1 << bit)).map(([, label]) => label);
  if (f.flags & 0x3838) notes.push('Do not rely on the saved stack frame');
  if (f.mpu_interval && f.flags & 0x10) {
    const remaining = f.registers.sp - f.mpu_interval[1];
    if (remaining >= 0 && remaining < 104)
      notes.push(`Possible stack overflow: SP is ${remaining} B above the denied interval`);
  }
  return notes.join(' · ') || 'Exception entry recorded';
}
export function routing(u: SerialPortStatus, dir: 'TX' | 'RX') {
  if (!u.routes) return 'not modeled';
  if (dir === 'RX' && u.half_duplex) return 'half duplex';
  return (
    u.routes
      .filter((r) => r.direction === dir)
      .map((r) => `${r.pin} AF${r.af} (${r.level})`)
      .join(', ') || 'not routed'
  );
}
export function portWarnings(u: SerialPortStatus) {
  const notes: string[] = [];
  if (u.enabled && !u.clock) notes.push('Clock off');
  if (u.enabled && !u.brr) notes.push('BRR is zero');
  if (u.enabled && !u.format) notes.push('Reserved word length');
  if (u.enabled && u.model === 'LPUART' && u.brr > 0 && u.brr < 0x300)
    notes.push('LPUART divider out of range');
  if (u.enabled && u.routes) {
    for (const dir of ['TX', 'RX'] as const) {
      if (dir === 'TX' ? !u.te : !u.re || u.half_duplex) continue;
      const routes = u.routes.filter((r) => r.direction === dir);
      if (!routes.length) notes.push(`No ${dir} pin selected by firmware`);
      if (routes.length > 1) notes.push(`Multiple ${dir} mappings`);
      if (routes.some((r) => r.level === 'conflict')) notes.push(`${dir} line conflict`);
    }
  }
  if (u.overruns) notes.push(`RX overrun ×${u.overruns}`);
  if (u.status & 1) notes.push('Parity error');
  if (u.status & 2) notes.push('Framing error');
  if (u.status & 4) notes.push('Noise');
  return notes;
}
