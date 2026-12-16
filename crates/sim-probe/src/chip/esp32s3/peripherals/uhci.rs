//! UHCI0 packet interface. The UART owns both FIFOs and both wire shifters.
//! A tagged GDMA byte can expand to two delimiters and one escape pair.
use super::{
    gdma::{Availability, Gdma},
    uart::Uart,
};

pub(in crate::chip::esp32s3) const BASE: u64 = 0x6001_4000;
const CONF: usize = 0;
const RAW: usize = 1;
const ENA: usize = 3;
const ESC: usize = 9;
const TABLE: usize = 28;
const LEN: usize = 32;
const SEP: u32 = 1 << 5;
const IDLE: u32 = 1 << 8;
const LENGTH: u32 = 1 << 9;
const BREAK: u32 = 1 << 12;

// Masks of retained, directly readable fields. ST and command ports have
// no backing latch. ACK_NUM_LOAD transfers the shadow into a separate latch.
const MASK: [u32; 34] = [
    0x1fff,
    0x1ff,
    0,
    0x1ff,
    0,
    0,
    0xbf,
    0,
    0,
    0xff,
    0xff_ffff,
    7,
    0,
    0x77,
    u32::MAX,
    u32::MAX,
    u32::MAX,
    u32::MAX,
    u32::MAX,
    u32::MAX,
    u32::MAX,
    u32::MAX,
    u32::MAX,
    u32::MAX,
    u32::MAX,
    u32::MAX,
    u32::MAX,
    u32::MAX,
    0xffffff,
    0xffffff,
    0xffffff,
    0xffffff,
    0x1fff,
    u32::MAX,
];
#[derive(Clone, PartialEq, Default)]
struct Encoder {
    open: bool,
    bytes: [u8; 4],
    separators: u8,
    len: u8,
}
impl Encoder {
    fn push(&mut self, b: u8, sep: bool) {
        self.bytes[self.len as usize] = b;
        self.separators |= u8::from(sep) << self.len;
        self.len += 1;
    }
}
#[derive(Clone, PartialEq, Default)]
struct Decoder {
    framed: bool,
    prefix: Option<u8>,
    count: u16,
    // Last payload when the terminal indication can arrive without a byte.
    held: Option<u8>,
    terminal: bool,
    // One bit after each as-yet-unread UART character, oldest at bit 0.
    boundaries: u128,
    idle_remaining: i64,
    // -1: already reported in this continuous low interval.
    low_age: i64,
}
#[derive(Clone, PartialEq)]
pub(in crate::chip::esp32s3) struct Uhci0 {
    regs: [u32; 34],
    ack: u8,
    tx: Encoder,
    rx: Decoder,
}
impl Default for Uhci0 {
    fn default() -> Self {
        let mut regs = [0; 34];
        for (i, v) in [
            (0, 0x6e0),
            (6, 0x33),
            (9, 0x33),
            (10, 0x810810),
            (28, 0xdcdbc0),
            (29, 0xdddbdb),
            (30, 0xdedb11),
            (31, 0xdfdb13),
            (32, 128),
            (33, 0x02010090),
        ] {
            regs[i] = v
        }
        Self {
            regs,
            ack: 0,
            tx: Default::default(),
            rx: Default::default(),
        }
    }
}
impl Uhci0 {
    pub fn selected(&self) -> u8 {
        ((self.regs[CONF] >> 2) & 7) as u8
    }
    pub fn irq(&self) -> bool {
        self.regs[RAW] & self.regs[ENA] != 0
    }
    pub fn peek(&self, off: u32) -> Option<u32> {
        if off & 3 != 0 {
            return None;
        }
        let i = (off / 4) as usize;
        Some(if i == 2 {
            self.regs[RAW] & self.regs[ENA]
        } else {
            *self.regs.get(i)?
        })
    }
    fn table_ok(regs: &[u32; 34]) -> bool {
        for shift in [0, 4] {
            for i in 0..4 {
                if regs[ESC] & (1 << (i + shift)) == 0 {
                    continue;
                }
                let a = regs[TABLE + i];
                if regs[CONF] & SEP != 0 && (a >> 8) as u8 == regs[TABLE] as u8 {
                    return false;
                }
                for j in 0..i {
                    let b = regs[TABLE + j];
                    if regs[ESC] & (1 << (j + shift)) != 0
                        && (a as u8 == b as u8 || a >> 8 == b >> 8)
                    {
                        return false;
                    }
                }
            }
        }
        true
    }
    pub fn cancel(&mut self, dirs: u8) {
        if dirs & 1 != 0 {
            self.rx = Default::default()
        }
        if dirs & 2 != 0 {
            self.tx = Default::default()
        }
    }
    pub fn write(&mut self, off: u32, value: u32) -> bool {
        let i = (off / 4) as usize;
        if off & 3 != 0 || i >= 34 {
            return false;
        }
        let v = value & MASK[i];
        match i {
            RAW => self.regs[RAW] = (self.regs[RAW] & 127 & !v) | (v & 0x180),
            4 => self.regs[RAW] &= !value,
            5 => self.regs[RAW] |= (value & 3) << 7,
            2 | 7 | 8 | 12 => return false,
            11 => {
                self.regs[i] = v;
                if value & 8 != 0 {
                    self.ack = v as u8
                }
            }
            // Quick-send arbitration, CRC and the HCI header are awaiting
            // S3 characterization. Reject activation before changing state.
            13 if value & 0x88 != 0 => return false,
            CONF | 6 | ESC | 28..=32 => {
                let mut next = self.regs;
                next[i] = v;
                let conf = next[CONF];
                let ce = (conf >> 2) & 7;
                if ce.count_ones() > 1
                    || ce != 0
                        && (conf & 0x4c0 != 0 || next[6] & 0x80 != 0 || !Self::table_ok(&next))
                {
                    return false;
                }
                if ce != 0 && self.selected() != 0 && ce != u32::from(self.selected()) {
                    return false;
                }
                if self.selected() != 0
                    && ce != 0
                    && self.regs[i] != v
                    && (i != CONF || (self.regs[i] ^ v) & !3 != 0)
                    && (self.tx != Encoder::default() || self.rx != Decoder::default())
                {
                    return false;
                }
                self.regs[i] = v;
                if ce == 0 {
                    self.cancel(3)
                } else {
                    self.cancel((conf & 3) as u8)
                }
            }
            _ => self.regs[i] = v,
        }
        true
    }
    fn rows(&self, shift: usize) -> impl Iterator<Item = (u8, u8, u8)> + '_ {
        self.regs[TABLE..TABLE + 4]
            .iter()
            .enumerate()
            .filter(move |(n, _)| self.regs[ESC] & (1 << (n + shift)) != 0)
            .map(|(_, r)| (*r as u8, (r >> 8) as u8, (r >> 16) as u8))
    }
    fn encode(&mut self, b: u8, last: bool) {
        let sep = self.regs[TABLE] as u8;
        let framed = self.regs[CONF] & SEP != 0;
        if framed && !self.tx.open {
            self.tx.push(sep, true);
        }
        let pair = self.rows(4).find(|r| r.0 == b);
        if let Some((_, a, c)) = pair {
            self.tx.push(a, false);
            self.tx.push(c, false)
        } else {
            self.tx.push(b, false)
        }
        if framed && last {
            self.tx.push(sep, true)
        }
        self.tx.open = framed && !last;
    }
    fn boundary(&mut self) {
        self.rx.terminal = self.rx.held.is_some();
        self.rx.count = 0;
        self.rx.prefix = None;
    }
    pub fn cpu_pop(&mut self) {
        if self.rx.boundaries & 1 != 0 {
            self.boundary()
        }
        self.rx.boundaries >>= 1;
    }
    pub fn observing_idle(&self) -> bool {
        self.regs[CONF] & (IDLE | 1) == IDLE
    }
    pub fn wire_tick(
        &mut self,
        uart: &mut Uart,
        was_receiving: bool,
        elapsed: super::clocks::Tick,
    ) {
        if self.regs[CONF] & (BREAK | 1) == BREAK {
            if !uart.rx_low() {
                self.rx.low_age = 0
            } else if self.rx.low_age >= 0 {
                if let Some(limit) = uart.break_interval() {
                    self.rx.low_age += uart.clock_step(elapsed);
                    if self.rx.low_age >= limit {
                        self.rx.low_age = -1;
                        uart.break_detected();
                        self.mark_boundary(uart.rx_len());
                    }
                }
            }
        }
        if !self.observing_idle() {
            return;
        }
        if uart.receiving() || !uart.rx_high() {
            self.rx.idle_remaining = 0
        } else if was_receiving {
            self.rx.idle_remaining = uart.idle_interval();
        } else if self.rx.idle_remaining > 0 {
            self.rx.idle_remaining = (self.rx.idle_remaining - uart.clock_step(elapsed)).max(0);
            if self.rx.idle_remaining == 0 {
                self.mark_boundary(uart.rx_len());
            }
        }
    }
    fn mark_boundary(&mut self, queued: usize) {
        if queued > 0 {
            self.rx.boundaries |= 1 << (queued - 1)
        } else {
            self.boundary()
        }
    }
    fn decode(&mut self, b: u8, end: bool, gdma: &mut Gdma) {
        let framed = self.regs[CONF] & SEP != 0;
        if framed && b == self.regs[TABLE] as u8 {
            self.regs[RAW] |= 2;
            self.boundary();
            self.rx.framed = true;
            return;
        }
        if framed && !self.rx.framed {
            return;
        }
        let payload = if let Some(first) = self.rx.prefix.take() {
            self.rows(0).find(|r| (r.1, r.2) == (first, b)).map(|r| r.0)
        } else if self.rows(0).any(|r| r.1 == b) {
            self.rx.prefix = Some(b);
            None
        } else {
            Some(b)
        };
        if let Some(data) = payload {
            if let Some(prev) = self.rx.held.take() {
                gdma.receive(2, prev, false)
            }
            if self.regs[CONF] & LENGTH != 0 && self.regs[LEN] != 0 {
                self.rx.count += 1
            }
            let eof = self.rx.count != 0 && u32::from(self.rx.count) == self.regs[LEN];
            if framed || self.regs[CONF] & (IDLE | BREAK) != 0 {
                self.rx.held = Some(data);
                if eof || end {
                    self.boundary()
                }
            } else {
                gdma.receive(2, data, eof);
                if eof {
                    self.rx.count = 0
                }
            }
        } else if end {
            self.boundary()
        }
    }
    pub fn due(&self, uart: &Uart, g: &Gdma, dma_on: bool) -> bool {
        self.rx.idle_remaining > 0
            || self.rx.low_age > 0
            || self.regs[CONF] & 2 == 0
                && uart.tx_space()
                && (self.tx.len > 0 || dma_on && g.available(2, true) == Availability::Ready)
            || self.regs[CONF] & 1 == 0
                && dma_on
                && (self.rx.terminal || uart.rx_len() != 0)
                && g.available(2, false) == Availability::Ready
    }
    pub fn service(&mut self, uart: &mut Uart, g: &mut Gdma, dma_on: bool) {
        if self.regs[CONF] & 2 == 0 && uart.tx_space() {
            if self.tx.len == 0 && dma_on {
                if let Some((b, last)) = g.pop_tagged(2) {
                    self.encode(b, last)
                }
            }
            if self.tx.len != 0 {
                let pushed = uart.write(0, u32::from(self.tx.bytes[0]));
                debug_assert!(pushed);
                self.regs[RAW] |= u32::from(self.tx.separators & 1);
                self.tx.bytes.copy_within(1.., 0);
                self.tx.bytes[3] = 0;
                self.tx.len -= 1;
                self.tx.separators >>= 1;
            }
        }
        if self.regs[CONF] & 1 == 0 && dma_on && g.available(2, false) == Availability::Ready {
            if self.rx.terminal {
                g.receive(2, self.rx.held.take().unwrap(), true);
                self.rx.terminal = false;
            } else if let Some(b) = uart.dma_pop() {
                let end = self.rx.boundaries & 1 != 0;
                self.rx.boundaries >>= 1;
                self.decode(b, end, g);
            }
        }
    }
    pub fn valid(&self, fifo: usize) -> bool {
        self.regs.iter().zip(MASK).all(|(v, m)| v & !m == 0)
            && self.ack < 8
            && self.selected().count_ones() <= 1
            && self.tx.len <= 4
            && self.tx.separators >> self.tx.len == 0
            && self.tx.bytes[self.tx.len as usize..]
                .iter()
                .all(|&b| b == 0)
            && (!self.rx.terminal || self.rx.held.is_some() && self.rx.count == 0)
            && (self.rx.count == 0
                || self.regs[CONF] & LENGTH != 0 && u32::from(self.rx.count) < self.regs[LEN])
            && (0..=50_330_880 * 1024i64).contains(&self.rx.idle_remaining)
            && (self.rx.idle_remaining == 0 || self.observing_idle())
            && (fifo >= 128 || self.rx.boundaries >> fifo == 0)
            && (self.rx.boundaries == 0 || self.regs[CONF] & (IDLE | BREAK) != 0)
            && (-1..50_330_880 * 10).contains(&self.rx.low_age)
            && (self.rx.low_age == 0 || self.regs[CONF] & BREAK != 0)
            && self
                .rx
                .prefix
                .is_none_or(|p| self.rows(0).any(|r| r.1 == p))
            && (self.regs[CONF] & SEP != 0
                || !self.tx.open && !self.rx.framed && self.tx.separators == 0)
            && (self.selected() != 0
                || self.tx == Default::default() && self.rx == Default::default())
            && (self.selected() == 0
                || self.regs[CONF] & 0x4c0 == 0
                    && self.regs[6] & 0x80 == 0
                    && Self::table_ok(&self.regs))
            && (self.regs[CONF] & 1 == 0 || self.rx == Default::default())
            && (self.regs[CONF] & 2 == 0 || self.tx == Default::default())
    }
    #[cfg(test)]
    pub fn corrupt(&mut self, k: usize) {
        match k {
            0 => self.regs[RAW] |= 512,
            1 => self.regs[CONF] |= 12,
            2 => self.ack = 8,
            3 => self.tx.len = 5,
            4 => self.rx.terminal = true,
            5 => self.rx.prefix = Some(0xff),
            6 => self.rx.boundaries = 1,
            _ => self.rx.idle_remaining = -1,
        }
    }
}
