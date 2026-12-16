import type { PinMeta } from './types.js';

export type DigitalLevel = 'low' | 'high' | 'floating' | 'conflict';
export type SignalEvent = { channel: string; position: number; seconds: number; flags: number } & (
  | { kind: 'pin' | 'uart_line'; value: DigitalLevel }
  | { kind: 'uart_tx' | 'uart_rx' | 'spi' | 'i2c'; value: number }
  | { kind: 'start' | 'stop' | 'partial'; value: string }
);
export interface SignalBatch {
  generation: number;
  token: number;
  position: number;
  seconds: number;
  events: SignalEvent[];
  dropped: number;
  initial?: boolean;
  ended?: string;
}
export type SignalOptions = {
  pins: string[];
  uart?: boolean;
  bus?:
    | { kind: 'spi'; clock: string; data: string; select: string; mode: 0 | 1 | 2 | 3 }
    | { kind: 'i2c'; clock: string; data: string };
};
export type SignalStop = () => Promise<void>;
export interface SignalSource {
  subscribe(options: SignalOptions, listener: (batch: SignalBatch) => void): Promise<SignalStop>;
}
export interface PinAction {
  id: string;
  title: string;
  run(pin: PinMeta): unknown;
}

/** Decode only observed edges. Retain phase across delivery boundaries, not sessions or gaps. */
export function busDecoder(bus: NonNullable<SignalOptions['bus']>) {
  const levels = new Map<string, DigitalLevel>();
  let active = false,
    bits = 0,
    word = 0;
  const clear = () => {
    bits = word = 0;
    active = false;
  };
  const binary = (level?: DigitalLevel) => level === 'low' || level === 'high';
  return (batch: SignalBatch): SignalBatch => {
    if (batch.initial) {
      levels.clear();
      clear();
    }
    const events: SignalEvent[] = [];
    for (const e of batch.events) {
      events.push(e);
      if (e.kind !== 'pin') continue;
      const prev = levels.get(e.channel);
      levels.set(e.channel, e.value);
      if (batch.initial || prev === e.value) continue;
      const mark = (kind: 'partial' | 'start' | 'stop', value: string) =>
        events.push({ ...e, channel: bus.kind, kind, value });
      if (bus.kind === 'spi' && e.channel === bus.select) {
        if (active && bits) mark('partial', `${bits} bits`);
        clear();
        active = prev === 'high' && e.value === 'low';
        continue;
      }
      if (
        bus.kind === 'i2c' &&
        e.channel === bus.data &&
        levels.get(bus.clock) === 'high' &&
        binary(prev) &&
        binary(e.value)
      ) {
        clear();
        active = e.value === 'low';
        if (active) mark('start', 'START');
        else mark('stop', 'STOP');
        continue;
      }
      if (!active || e.channel !== bus.clock) continue;
      // Some controllers tri-state SCK between complete words with CS still low.
      // Reacquiring the idle level is not a clock edge. Never stitch partial bytes.
      if (
        bus.kind === 'spi' &&
        !bits &&
        (prev === 'floating' || e.value === 'floating') &&
        (prev === 'floating' ? e.value : prev) === (bus.mode >= 2 ? 'high' : 'low')
      )
        continue;
      if (!binary(prev) || !binary(e.value)) {
        mark('partial', 'Unknown level');
        clear();
        continue;
      }
      const rising = bus.kind === 'i2c' || bus.mode === 0 || bus.mode === 3;
      if ((e.value === 'high') !== rising) continue;
      const bit = levels.get(bus.data);
      if (!binary(bit)) {
        mark('partial', 'Unknown data');
        clear();
        continue;
      }
      if (bits === 8) {
        events.push({ ...e, channel: 'i2c', kind: 'i2c', value: word, flags: Number(bit === 'high') });
        bits = word = 0;
      } else {
        word = (word << 1) | Number(bit === 'high');
        if (++bits === 8 && bus.kind === 'spi') {
          events.push({ ...e, channel: 'spi', kind: 'spi', value: word });
          bits = word = 0;
        }
      }
    }
    if (batch.ended || batch.dropped) {
      clear();
      levels.clear();
    }
    return { ...batch, events };
  };
}
