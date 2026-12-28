//! Pin-capable USART v2. Only timed transitions touch shifters. GPIO muxing,
//! contention and external wiring belong to PinMux, never to the byte console.
use super::*;
use crate::fabric::digital::{Drive, Level};
const FIFO: u32 = 1 << 29;
const TXFE: u32 = 1 << 23;
const RXFF: u32 = 1 << 24;
const RXFT: u32 = 1 << 26;
const TXFT: u32 = 1 << 27;
const BUSY: u32 = 1 << 16;
#[derive(Clone, Copy, Debug)]
struct Format {
    period: u64,
    bits: u8,
    parity: Option<bool>,
    stop_halves: u64,
    sample_step: u64,
}
impl Format {
    fn data_mask(self) -> u32 {
        (1 << (self.bits - u8::from(self.parity.is_some()))) - 1
    }
    fn encode(self, data: u32) -> u32 {
        let d = data & self.data_mask();
        if let Some(odd) = self.parity {
            d | (((d.count_ones() & 1) ^ u32::from(odd)) << (self.bits - 1))
        } else {
            d
        }
    }
    fn stop(self) -> u64 {
        self.period.saturating_mul(self.stop_halves).div_ceil(2)
    }
    fn duration(self) -> u64 {
        self.period
            .saturating_mul(u64::from(self.bits) + 1)
            .saturating_add(self.stop())
    }
}
#[derive(Clone, Copy, Debug)]
struct Tx {
    format: Format,
    word: u32,
    bit: u8,
}
#[derive(Clone, Copy, Debug)]
struct Rx {
    format: Format,
    word: u32,
    bit: u8,
    high: u8,
    votes: u8,
    flags: u32,
}
#[derive(Clone, Debug, Default)]
pub(super) struct Wire {
    tx: Option<Tx>,
    queue: VecDeque<u32>,
    received: VecDeque<(u32, u32)>,
    line: Option<bool>,
    rx: Option<Rx>,
    rx_due: Option<u64>,
    tx_due: Option<u64>,
    paused: Option<u64>,
}
impl Usart {
    pub(crate) fn attach_pins(&mut self) {
        self.wire = Some(Wire::default());
    }
    pub(crate) fn has_pins(&self) -> bool {
        self.wire.is_some()
    }
    pub(super) fn wire_busy(&self) -> bool {
        self.wire
            .as_ref()
            .is_some_and(|w| w.tx_due.is_some() || w.rx.is_some())
    }
    pub(super) fn wire_clock(&mut self, now: u64) {
        let running = self.operational();
        let Some(w) = self.wire.as_mut() else {
            return;
        };
        if !running {
            w.paused.get_or_insert(now);
        } else if let Some(start) = w.paused.take() {
            for d in [&mut w.tx_due, &mut w.rx_due, &mut self.idle_at] {
                if let Some(t) = *d {
                    *d = self.time.after(now, t.saturating_sub(start));
                }
            }
        }
        self.update_ack();
    }
    fn operational(&self) -> bool {
        self.bus_on && self.kernel_div != Some(0.)
    }
    pub(crate) fn external_rx_enabled(&self) -> bool {
        self.operational() && self.enabled_rx() && self.cr3 & CR3_HDSEL == 0 && self.brr != 0
    }
    fn format(&self) -> Format {
        let bits = if self.cr1 & CR1_M1 != 0 {
            7
        } else if self.cr1 & CR1_M0 != 0 {
            9
        } else {
            8
        };
        let period = self.bit_cycles();
        let samples = if self.cr1 & CR1_OVER8 == 0 { 16 } else { 8 };
        let sample_step = if self.cr3 & (1 << 11) == 0 {
            period / samples
        } else {
            0
        };
        Format {
            bits,
            period,
            stop_halves: [2, 1, 4, 3][((self.cr2 >> 12) & 3) as usize],
            parity: (self.cr1 & CR1_PCE != 0).then_some(self.cr1 & (1 << 9) != 0),
            sample_step,
        }
    }
    pub(super) fn wire_period(&self) -> u64 {
        self.format().duration()
    }
    pub(super) fn wire_due(&self) -> Option<u64> {
        let w = self.wire.as_ref()?;
        if w.paused.is_some() {
            return None;
        }
        [w.rx_due, w.tx_due, self.idle_at]
            .into_iter()
            .flatten()
            .min()
    }
    pub(crate) fn tx_drive(&self) -> Drive {
        if !self.enabled_tx() || !self.operational() {
            return Drive::HighZ;
        }
        match self.wire.as_ref().and_then(|w| w.tx) {
            Some(tx) if tx.bit == 0 => Drive::Low,
            Some(tx) if tx.bit <= tx.format.bits && tx.word & (1 << (tx.bit - 1)) == 0 => {
                Drive::Low
            }
            _ => Drive::High,
        }
    }
    fn capacity(&self) -> usize {
        if self.cr1 & FIFO != 0 {
            8
        } else {
            1
        }
    }
    fn fifo_flags(&mut self) {
        let w = self.wire.as_ref().unwrap();
        let cap = self.capacity();
        let mut flags = 0;
        if w.queue.len() < cap {
            flags |= ISR_TXE;
        }
        if let Some(&(data, _)) = w.received.front() {
            self.rdr = data;
            flags |= ISR_RXNE;
        }
        if cap > 1 {
            let threshold =
                |shift: u32| [1, 2, 4, 6, 7, 8, 9, 9][((self.cr3 >> shift) & 7) as usize];
            if w.queue.is_empty() {
                flags |= TXFE;
            }
            if w.received.len() == cap {
                flags |= RXFF;
            }
            if w.received.len() >= threshold(25) {
                flags |= RXFT;
            }
            if cap.saturating_sub(w.queue.len()) >= threshold(29) {
                flags |= TXFT;
            }
        }
        self.isr = (self.isr & !(ISR_TXE | ISR_RXNE | TXFE | RXFF | RXFT | TXFT)) | flags;
    }
    pub(super) fn fifo_irq(&self) -> bool {
        self.cr1 & FIFO != 0
            && [
                (self.cr3, 23, TXFT),
                (self.cr3, 28, RXFT),
                (self.cr1, 30, TXFE),
                (self.cr1, 31, RXFF),
            ]
            .iter()
            .any(|&(reg, bit, flag)| reg & (1 << bit) != 0 && self.isr & flag != 0)
    }
    pub(super) fn wire_write(&mut self, offset: u32, value: u32, a: Access) {
        let lane = super::super::access::payload(u32::MAX, offset, a.width);
        let merge = |old: u32| (old & !lane) | value;
        match offset & !3 {
            0 => {
                let old = self.cr1;
                let mut next = merge(old);
                if old & CR1_UE != 0 && next & CR1_UE != 0 {
                    next = (next & !FIFO) | (old & FIFO);
                }
                self.write_cr1(next);
                let tx = self.enabled_tx();
                let rx = self.enabled_rx();
                let w = self.wire.as_mut().unwrap();
                if !tx {
                    w.tx = None;
                    w.tx_due = None;
                    w.queue.clear();
                    self.isr |= ISR_TC;
                }
                if !rx {
                    w.rx = None;
                    w.rx_due = None;
                    self.idle_at = None;
                    self.isr &= !BUSY;
                }
                if next & CR1_UE == 0 {
                    w.received.clear();
                    self.isr = ISR_TXE | ISR_TC;
                }
            }
            4 => self.cr2 = merge(self.cr2),
            8 => self.cr3 = merge(self.cr3),
            12 => self.brr = merge(self.brr) & if self.lpuart { 0xfffff } else { 0xffff },
            24 => {
                let w = self.wire.as_mut().unwrap();
                if value & 8 != 0 {
                    w.received.clear();
                }
                if value & 16 != 0 {
                    w.queue.clear();
                }
            }
            32 => self.isr &= !(value & 0x00121b5f),
            40 => {
                if !self.enabled_tx() {
                    self.last_limit = Some(AccessLimitation::SerialTxDisabled);
                    return;
                }
                if !self.operational() || self.brr == 0 {
                    self.last_limit = Some(AccessLimitation::KernelClockOff);
                    return;
                }
                let cap = self.capacity();
                let w = self.wire.as_mut().unwrap();
                if w.queue.len() >= cap {
                    self.last_limit = Some(AccessLimitation::SerialTxOverwrite);
                    return;
                }
                w.queue.push_back(value & 0x1ff);
                self.isr &= !ISR_TC;
                if w.tx.is_none() && w.tx_due.is_none() {
                    let k = self.kernel_div.unwrap_or(self.clk_mul as f64);
                    w.tx_due = self.time.after(a.position, (k.ceil() as u64).max(1));
                }
            }
            44 => self.presc = merge(self.presc) & 15,
            _ => self.last_limit = Some(AccessLimitation::RegisterNotModeled),
        }
        self.fifo_flags();
    }
    fn step_tx(&mut self, t: u64) {
        let format = self.format();
        let w = self.wire.as_mut().unwrap();
        w.tx_due = None;
        if let Some(mut tx) = w.tx.take() {
            tx.bit += 1;
            if tx.bit <= tx.format.bits + 1 {
                let dt = if tx.bit <= tx.format.bits {
                    tx.format.period
                } else {
                    tx.format.stop()
                };
                w.tx = Some(tx);
                w.tx_due = self.time.after(t, dt);
                return;
            }
            self.traffic.tx = self.traffic.tx.saturating_add(1);
            self.tx_log
                .push((t, (tx.word & tx.format.data_mask()) as u8));
        }
        if let Some(data) = w.queue.pop_front() {
            w.tx = Some(Tx {
                format,
                word: format.encode(data),
                bit: 0,
            });
            w.tx_due = self.time.after(t, format.period);
        } else {
            self.isr |= ISR_TC;
        }
        self.fifo_flags();
    }
    pub(crate) fn rx_level(&mut self, now: u64, level: Level) {
        let enable = self.external_rx_enabled();
        let format = self.format();
        let w = self.wire.as_mut().unwrap();
        let old = w.line;
        w.line = level.as_bool();
        if !enable {
            return;
        }
        if w.line.is_none() {
            w.rx = None;
            w.rx_due = None;
            self.isr &= !BUSY;
            self.idle_at = None;
            return;
        }
        if old == Some(true) && w.line == Some(false) {
            self.idle_at = None;
            if w.rx.is_none() {
                self.isr |= BUSY;
                w.rx = Some(Rx {
                    format,
                    word: 0,
                    bit: 0,
                    high: 0,
                    votes: 0,
                    flags: 0,
                });
                w.rx_due = self
                    .time
                    .after(now, format.period.div_ceil(2) - format.sample_step);
            }
        }
    }
    fn step_rx(&mut self, t: u64) {
        let w = self.wire.as_mut().unwrap();
        w.rx_due = None;
        let Some(mut rx) = w.rx.take() else {
            return;
        };
        let step = rx.format.sample_step;
        rx.high += u8::from(w.line == Some(true));
        rx.votes += 1;
        if step > 0 && rx.votes < 3 {
            w.rx = Some(rx);
            w.rx_due = self.time.after(t, step);
            return;
        }
        let high = rx.high * 2 > rx.votes;
        if rx.high > 0 && rx.high < rx.votes {
            rx.flags |= ISR_NE;
        }
        if rx.bit == 0 && high {
            self.isr &= !BUSY;
            return;
        }
        if rx.bit > rx.format.bits {
            self.isr &= !BUSY;
            if !high {
                rx.flags |= ISR_FE;
            }
            if rx.format.encode(rx.word) != rx.word {
                rx.flags |= ISR_PE;
            }
            self.receive_word(t, rx.word & rx.format.data_mask(), rx.flags);
            return;
        }
        if rx.bit != 0 && high {
            rx.word |= 1 << (rx.bit - 1);
        }
        rx.bit += 1;
        rx.votes = 0;
        rx.high = 0;
        w.rx = Some(rx);
        w.rx_due = self.time.after(t, rx.format.period - 2 * step);
    }
    pub(super) fn receive_word(&mut self, t: u64, word: u32, flags: u32) {
        let cap = self.capacity();
        let w = self.wire.as_mut().unwrap();
        self.rx_bytes = self.rx_bytes.saturating_add(1);
        if w.received.len() >= cap {
            self.overruns = self.overruns.saturating_add(1);
            if self.cr3 & (1 << 12) == 0 {
                self.isr |= ISR_ORE;
            }
        } else {
            if w.received.is_empty() {
                self.isr |= flags;
            }
            w.received.push_back((word, flags));
        }
        self.fifo_flags();
        self.idle_at = self.time.after(t, self.wire_period());
    }
    pub(super) fn pop_word(&mut self) -> u32 {
        let data = self.rdr;
        let w = self.wire.as_mut().unwrap();
        w.received.pop_front();
        if let Some(&(_, flags)) = w.received.front() {
            self.isr |= flags;
        }
        self.fifo_flags();
        data
    }
    pub(super) fn step_wire(&mut self, t: u64) {
        let w = self.wire.as_ref().unwrap();
        if w.paused.is_some() {
            return;
        }
        let (tx, rx) = (w.tx_due == Some(t), w.rx_due == Some(t));
        if tx {
            self.step_tx(t);
        }
        if rx {
            self.step_rx(t);
        }
        if self.idle_at == Some(t) {
            self.idle_at = None;
            if self.wire.as_ref().unwrap().line != Some(false) {
                self.isr |= ISR_IDLE;
            }
        }
    }
}
