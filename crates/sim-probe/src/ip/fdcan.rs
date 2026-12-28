//! STM32 M_CAN. Logical RAM offset 0x800; address map can split control and RAM.
//! RAM offsets below are word indices, fixed by the STM32 integration.
use super::{access, serial_time::SerialTime};
use crate::{
    component::*,
    fabric::frame::{CanFrame, CanPacket, FdFlags, FD_LENGTH},
};

#[cfg(test)]
#[path = "fdcan_tests.rs"]
mod tests;

const EXT: usize = 28;
const RX: [usize; 2] = [44, 98];
const EVENT: usize = 152;
const TX: usize = 158;
const ELEMENT: usize = 18;
const RAM: u32 = 0x800;
const RAM_WORD: usize = RAM as usize / 4;
const RAM_WORDS: usize = TX + 3 * ELEMENT;
const RAM_END: usize = RAM_WORD + RAM_WORDS;
const ID: u32 = 0x1fff_ffff;

// Indices in the register file, in the same order as FDCAN_GlobalTypeDef.
const DBTP: usize = 0x00c / 4;
const TEST: usize = 0x010 / 4;
const RWD: usize = 0x014 / 4;
const CCCR: usize = 0x018 / 4;
const NBTP: usize = 0x01c / 4;
const TSCC: usize = 0x020 / 4;
const TSCV: usize = 0x024 / 4;
const TOCC: usize = 0x028 / 4;
const TOCV: usize = 0x02c / 4;
const ECR: usize = 0x040 / 4;
const PSR: usize = 0x044 / 4;
const TDCR: usize = 0x048 / 4;
const IR: usize = 0x050 / 4;
const IE: usize = 0x054 / 4;
const ILS: usize = 0x058 / 4;
const ILE: usize = 0x05c / 4;
const RXGFC: usize = 0x080 / 4;
const XIDAM: usize = 0x084 / 4;
const HPMS: usize = 0x088 / 4;
const RXF0S: usize = 0x090 / 4;
const RXF0A: usize = 0x094 / 4;
const RXF1S: usize = 0x098 / 4;
const RXF1A: usize = 0x09c / 4;
const TXBC: usize = 0x0c0 / 4;
const TXFQS: usize = 0x0c4 / 4;
const TXBRP: usize = 0x0c8 / 4;
const TXBAR: usize = 0x0cc / 4;
const TXBCR: usize = 0x0d0 / 4;
const TXBTO: usize = 0x0d4 / 4;
const TXBCF: usize = 0x0d8 / 4;
const TXBTIE: usize = 0x0dc / 4;
const TXBCIE: usize = 0x0e0 / 4;
const TXEFS: usize = 0x0e4 / 4;
const TXEFA: usize = 0x0e8 / 4;
const CKDIV: usize = 0x100 / 4;

const INIT: u32 = 1;
const CCE: u32 = 2;
const CSR: u32 = 1 << 4;
const MON: u32 = 1 << 5;
const TEST_MODE: u32 = 1 << 7;
const FDOE: u32 = 1 << 8;
const BRSE: u32 = 1 << 9;
const GROUPS: [u32; 7] = [7, 0x38, 0x1c0, 0x1e00, 0xe000, 0x3_0000, 0xfc_0000];
const HPM: u32 = 1 << 6;
const TC: u32 = 1 << 7;
const TCF: u32 = 1 << 8;
const TFE: u32 = 1 << 9;
const TEFN: u32 = 1 << 10;
const TEFF: u32 = 1 << 11;
const TEFL: u32 = 1 << 12;

#[derive(Clone, Copy, Debug, Default)]
struct Ring {
    get: usize,
    fill: usize,
}
impl Ring {
    fn put(self) -> usize {
        (self.get + self.fill) % 3
    }
    fn status(self, lost: bool) -> u32 {
        self.fill as u32
            | (self.get as u32) << 8
            | (self.put() as u32) << 16
            | u32::from(self.fill == 3) << 24
            | u32::from(lost) << 25
    }
    fn ack(&mut self, index: usize) {
        if index < 3 {
            let removed = (index + 3 - self.get) % 3 + 1;
            if removed <= self.fill {
                self.get = (index + 1) % 3;
                self.fill -= removed;
            }
        }
    }
    fn push(&mut self, overwrite: bool) -> Option<usize> {
        let slot = self.put();
        if self.fill < 3 {
            self.fill += 1;
        } else if overwrite {
            self.get = (self.get + 1) % 3;
        } else {
            return None;
        }
        Some(slot)
    }
}

struct Accepted {
    fifo: usize,
    index: Option<u32>, // None: accepted by ANFS/ANFE
    priority: bool,
}

#[derive(Clone, Debug)]
struct Flight {
    slot: usize,
    frame: CanFrame,
    header: [u32; 2],
    stamp: u32,
    deadline: Option<u64>,
    epoch: u64,
    remaining_ticks: f64,
}

#[derive(Clone, Debug)]
pub struct FdCan {
    reg: [u32; CKDIV + 1],
    ram: [u32; RAM_WORDS],
    rx: [Ring; 2],
    events: Ring,
    // The sequence has at most three entries. Removal also handles cancellation holes.
    order: Vec<usize>,
    put: usize,
    flight: Option<Flight>,
    pub(crate) require_ack: bool,
    held: bool,
    tec: u16,
    acknowledged: bool,
    collision: bool,
    packets: Vec<CanPacket>,
    bus_on: bool,
    ratio: f64, // HCLK / kernel clock, zero while either clock is stopped
    stamp_epoch: u64,
    stamp_base: u16,
    pub(crate) time: SerialTime,
}
impl Default for FdCan {
    fn default() -> Self {
        let mut reg = [0; CKDIV + 1];
        for (r, v) in [
            (0, 0x3214_1218),
            (1, 0x8765_4321),
            (DBTP, 0xa33),
            (CCCR, INIT),
            (NBTP, 0x0600_0a03),
            (TOCC, 0xffff_0000),
            (TOCV, 0xffff),
            (PSR, 0x707),
            (XIDAM, ID),
        ] {
            reg[r] = v;
        }
        Self {
            reg,
            ram: [0; RAM_WORDS],
            rx: Default::default(),
            events: Ring::default(),
            order: Vec::new(),
            put: 0,
            flight: None,
            require_ack: false,
            held: false,
            tec: 0,
            acknowledged: false,
            collision: false,
            packets: Vec::new(),
            bus_on: false,
            ratio: 0.0,
            stamp_epoch: 0,
            stamp_base: 0,
            time: Default::default(),
        }
    }
}
impl FdCan {
    pub(crate) fn contender(&self) -> Option<(u64, (u32, bool, u32, bool))> {
        let f = self.flight.as_ref()?;
        if self.loopback() || self.ratio == 0. {
            return None;
        }
        let id = f.frame.id();
        let ext = f.frame.extended();
        Some((
            f.epoch,
            (
                if ext { id >> 18 } else { id },
                ext,
                if ext { id & 0x3ffff } else { 0 },
                f.frame.rtr(),
            ),
        ))
    }
    pub(crate) fn defer(&mut self, hold: bool, now: u64) {
        if self.held && !hold && self.ratio > 0. {
            self.flight = None;
            self.start(now);
        }
        self.held = hold;
    }
    pub(crate) fn offered(&self) -> Option<(CanFrame, f64)> {
        let f = self.flight.as_ref()?;
        if self.held || self.loopback() || self.ratio == 0. {
            return None;
        }
        Some((
            f.frame.clone(),
            self.ratio * f64::from(self.nominal_ticks()),
        ))
    }
    pub(crate) fn compatible(&self, frame: &CanFrame, period: f64) -> Option<bool> {
        if !self.bus_on
            || self.ratio == 0.
            || self.loopback()
            || self.reg[CCCR] & INIT != 0
            || frame.is_fd() && self.reg[CCCR] & FDOE == 0
            || (self.ratio * f64::from(self.nominal_ticks()) - period).abs() > period * 0.01
        {
            return None;
        }
        Some(self.reg[CCCR] & MON == 0)
    }
    pub(crate) fn pending_frame(&self) -> Option<&CanFrame> {
        self.flight.as_ref().map(|f| &f.frame)
    }
    pub(crate) fn bus_result(&mut self, ack: bool, conflict: bool) {
        self.acknowledged = ack;
        self.collision = conflict;
    }
    pub(crate) fn finish_co_transmission(&mut self, now: u64) {
        // The shared bus produces one packet, even if several controllers
        // transmit identical bits and another station acknowledges it.
        self.held = false;
        if let Some(f) = &mut self.flight {
            f.deadline = Some(now);
            self.finish(now, false);
        }
    }
    fn update_errors(&mut self) {
        let state = (u32::from(self.tec >= 96) << 6)
            | (u32::from(self.tec >= 128) << 5)
            | (u32::from(self.tec >= 256) << 7);
        self.reg[IR] |= ((self.reg[PSR] ^ state) & 0xe0) << 12;
        self.reg[PSR] = (self.reg[PSR] & !0xe0) | state;
        self.reg[ECR] = (self.reg[ECR] & !255) | u32::from(self.tec.min(255));
    }
    fn transmit_error(&mut self, now: u64, slot: usize, conflict: bool) {
        self.reg[IR] |= 1 << 21;
        self.reg[PSR] = (self.reg[PSR] & !7) | if conflict { 4 } else { 3 };
        // Error passive ACK exception: an isolated transmitter must not
        // reach bus-off solely by not receiving any ACK.
        if conflict || self.tec < 128 {
            self.tec = (self.tec + 8).min(256);
        }
        self.update_errors();
        if self.tec >= 256 {
            self.reg[CCCR] |= INIT;
            return;
        }
        if self.reg[CCCR] & 64 != 0 {
            self.cancel(1 << slot, now);
        } else {
            self.start(now);
        }
    }
    pub fn irq_port(&self, port: u8) -> bool {
        port < 2
            && self.reg[ILE] & (1 << port) != 0
            && GROUPS.iter().enumerate().any(|(g, mask)| {
                self.reg[IR] & self.reg[IE] & mask != 0
                    && (self.reg[ILS] >> g) & 1 == u32::from(port)
            })
    }
    fn loopback(&self) -> bool {
        self.reg[CCCR] & TEST_MODE != 0 && self.reg[TEST] & 16 != 0
    }
    fn prescaler(&self) -> u32 {
        (2 * self.reg[CKDIV]).max(1)
    }
    fn nominal_ticks(&self) -> u32 {
        let n = self.reg[NBTP];
        self.prescaler() * (1 + ((n >> 16) & 511)) * (3 + ((n >> 8) & 255) + (n & 127))
    }
    fn timestamp(&self, now: u64) -> u16 {
        if self.reg[TSCC] & 3 != 1 {
            return 0;
        }
        if self.ratio == 0.0 || self.reg[CCCR] & INIT != 0 {
            return self.stamp_base;
        }
        let period = self.ratio * f64::from(self.nominal_ticks() * (1 + (self.reg[TSCC] >> 16)));
        self.stamp_base
            .wrapping_add(((now.saturating_sub(self.stamp_epoch) as f64 / period) as u64) as u16)
    }
    fn sync_timestamp(&mut self, now: u64) {
        self.stamp_base = self.timestamp(now);
        self.stamp_epoch = now;
    }
    pub fn set_clock(&mut self, on: bool, bus: u64, kernel: Option<f64>, now: u64) {
        let ratio = if on {
            kernel.unwrap_or(bus.max(1) as f64)
        } else {
            0.0
        };
        if (on, ratio) == (self.bus_on, self.ratio) {
            return;
        }
        self.sync_timestamp(now);
        if let Some(f) = &mut self.flight {
            if self.ratio > 0.0 {
                let elapsed = now.saturating_sub(f.epoch) as f64 / self.ratio;
                f.remaining_ticks = (f.remaining_ticks - elapsed).max(0.0);
            }
            f.epoch = now;
            f.deadline = None;
            if ratio > 0.0 {
                f.deadline = self
                    .time
                    .after(now, (f.remaining_ticks * ratio).ceil().max(1.0) as u64);
            }
        }
        self.bus_on = on;
        self.ratio = ratio;
        self.start(now);
    }
    fn priority(&self, slot: usize) -> (u32, bool, u32, bool, usize) {
        let h = self.ram[TX + slot * ELEMENT];
        let id = h & ID;
        (
            id >> 18,
            h & (1 << 30) != 0,
            if h & (1 << 30) != 0 { id & 0x3ffff } else { 0 },
            h & (1 << 29) != 0,
            slot,
        )
    }
    fn tx_frame(&self, slot: usize) -> CanFrame {
        let words = &self.ram[TX + slot * ELEMENT..][..ELEMENT];
        let (h, t) = (words[0], words[1]);
        let extended = h & (1 << 30) != 0;
        let id = (h & ID) >> if extended { 0 } else { 18 };
        let dlc = ((t >> 16) & 15) as u8;
        let fd = self.reg[CCCR] & FDOE != 0 && t & (1 << 21) != 0;
        let remote = !fd && h & (1 << 29) != 0;
        let len = if fd {
            FD_LENGTH[usize::from(dlc)]
        } else if remote {
            0
        } else {
            usize::from(dlc.min(8))
        };
        let data = words[2..]
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .take(len)
            .collect();
        if fd {
            let flags = FdFlags {
                brs: self.reg[CCCR] & BRSE != 0 && t & (1 << 20) != 0,
                esi: h >> 31 != 0,
            };
            CanFrame::fd(id, extended, flags, dlc, data).expect("masked FD header")
        } else {
            CanFrame::classic_wire(id, extended, remote, dlc, data)
        }
    }
    // Unstuffed frame estimate, including intermission. Arbitration and ACK/EOF
    // use NBTP; only the FD data/CRC phase may use the faster DBTP rate.
    fn duration(&self, f: &CanFrame) -> u64 {
        let nominal = self.nominal_ticks();
        let arbitration = if f.extended() { 52 } else { 32 };
        let crc = if !f.is_fd() {
            15
        } else if f.data().len() <= 16 {
            17 + 5
        } else {
            21 + 5
        };
        let d = self.reg[DBTP];
        let data = if f.fd_flags().is_some_and(|flags| flags.brs) {
            self.prescaler() * (1 + ((d >> 16) & 31)) * (3 + ((d >> 8) & 31) + ((d >> 4) & 15))
        } else {
            nominal
        };
        u64::from(arbitration * nominal) + u64::from((crc + 8 * f.data().len() as u32) * data)
    }
    fn start(&mut self, now: u64) {
        if self.flight.is_some()
            || self.ratio == 0.0
            || self.reg[CCCR] & INIT != 0
            || (self.reg[CCCR] & MON != 0 && !self.loopback())
        {
            return;
        }
        let slot = if self.reg[TXBC] == 0 {
            self.order.first().copied()
        } else {
            self.order.iter().copied().min_by_key(|&b| self.priority(b))
        };
        let Some(slot) = slot else { return };
        let frame = self.tx_frame(slot);
        let ticks = self.duration(&frame) as f64;
        let at = self
            .time
            .after(now, (ticks * self.ratio).ceil().max(1.0) as u64);
        let base = TX + slot * ELEMENT;
        self.flight = Some(Flight {
            slot,
            frame,
            header: [self.ram[base], self.ram[base + 1]],
            stamp: u32::from(self.timestamp(now)),
            deadline: at,
            epoch: now,
            remaining_ticks: ticks,
        });
    }
    fn update_put(&mut self) {
        if self.reg[TXBC] != 0 {
            self.put = 0;
        }
        for _ in 0..3 {
            if self.reg[TXBRP] & (1 << self.put) == 0 {
                break;
            }
            self.put = (self.put + 1) % 3;
        }
    }
    fn submit(&mut self, mask: u32, now: u64) {
        for b in 0..3 {
            let bit = 1 << b;
            if mask & bit != 0 && self.reg[TXBRP] & bit == 0 {
                self.reg[TXBRP] |= bit;
                self.reg[TXBTO] &= !bit;
                self.reg[TXBCF] &= !bit;
                self.order.push(b);
                if b == self.put {
                    self.put = (b + 1) % 3;
                }
            }
        }
        self.update_put();
        self.start(now);
    }
    fn retire(&mut self, b: usize) {
        self.order.retain(|&slot| slot != b);
        self.reg[TXBRP] &= !(1 << b);
        if self.order.is_empty() {
            self.reg[IR] |= TFE;
        }
        self.update_put();
    }
    fn cancel(&mut self, mask: u32, now: u64) {
        for b in 0..3 {
            let bit = 1 << b;
            if self.reg[TXBRP] & mask & bit != 0 {
                if self.flight.as_ref().is_some_and(|f| f.slot == b) {
                    self.flight = None;
                }
                self.retire(b);
                self.reg[TXBCF] |= bit;
                if self.reg[TXBCIE] & bit != 0 {
                    self.reg[IR] |= TCF;
                }
            }
        }
        self.start(now);
    }

    // Return the first terminal match. Priority-only elements report HPMS
    // without consuming an RX slot and allow a following filter to store it.
    fn filter(&mut self, f: &CanFrame) -> Option<Accepted> {
        let g = self.reg[RXGFC];
        let ext = f.extended();
        if f.rtr() && g & (if ext { 1 } else { 2 }) != 0 {
            return None;
        }
        let count = if ext {
            ((g >> 24) & 15).min(8)
        } else {
            ((g >> 16) & 63).min(28)
        };
        let mut priority_only = false;
        for i in 0..count as usize {
            let (action, kind, a, b) = if ext {
                let base = EXT + 2 * i;
                let (a, b) = (self.ram[base], self.ram[base + 1]);
                (a >> 29, b >> 30, a & ID, b & ID)
            } else {
                let s = self.ram[i];
                ((s >> 27) & 7, s >> 30, (s >> 16) & 0x7ff, s & 0x7ff)
            };
            let id = if ext && kind != 3 {
                f.id() & self.reg[XIDAM]
            } else {
                f.id()
            };
            let matched = match kind {
                0 => (a..=b).contains(&id),
                1 => id == a || id == b,
                2 => (id ^ a) & b == 0,
                _ => ext && (a..=b).contains(&id),
            };
            if !matched {
                continue;
            }
            let idx = i as u32;
            match action {
                1 | 2 | 5 | 6 => {
                    return Some(Accepted {
                        fifo: usize::from(action == 2 || action == 6),
                        index: Some(idx),
                        priority: action >= 5,
                    })
                }
                3 => return None,
                4 => {
                    self.high_priority(ext, idx, 0, 0);
                    priority_only = true;
                }
                _ => {}
            }
        }
        let an = (g >> if ext { 2 } else { 4 }) & 3;
        (!priority_only && an < 2).then_some(Accepted {
            fifo: an as usize,
            index: None,
            priority: false,
        })
    }
    fn high_priority(&mut self, ext: bool, index: u32, storage: u32, slot: usize) {
        self.reg[HPMS] = (u32::from(ext) << 15) | (index << 8) | (storage << 6) | slot as u32;
        self.reg[IR] |= HPM;
    }
    fn receive(&mut self, f: &CanFrame, stamp: u32) {
        let flags = f.fd_flags().unwrap_or(FdFlags {
            esi: false,
            brs: false,
        });
        self.reg[PSR] &= !7;
        if f.is_fd() {
            self.reg[PSR] = (self.reg[PSR] & !0x3f00)
                | (1 << 13)
                | (u32::from(flags.brs) << 12)
                | (u32::from(flags.esi) << 11);
        }
        let Some(Accepted {
            fifo,
            index,
            priority,
        }) = self.filter(f)
        else {
            return;
        };
        let shift = 3 * fifo;
        if self.rx[fifo].fill == 3 {
            self.reg[IR] |= 4 << shift;
        }
        let overwrite = self.reg[RXGFC] & (1 << (9 - fifo)) != 0;
        let slot = self.rx[fifo].push(overwrite);
        if priority {
            self.high_priority(
                f.extended(),
                index.expect("only a filter element can set priority"),
                if slot.is_some() { 2 + fifo as u32 } else { 1 },
                slot.unwrap_or(0),
            );
        }
        let Some(slot) = slot else {
            return;
        };
        self.reg[IR] |= 1 << shift;
        if self.rx[fifo].fill == 3 {
            self.reg[IR] |= 2 << shift;
        }
        let base = RX[fifo] + slot * ELEMENT;
        // Silicon-calibrated (STM32U585CI M_CAN v3.2.1): standard RX elements place
        // the 11-bit ID in R0[28:18] while retaining the arbitration shift residue
        // ((id << 1) | rtr) in R0[11:0]; HAL masks standard IDs with 0x1FFC_0000.
        let id_bits = if f.extended() {
            f.id()
        } else {
            (f.id() << 18) | (f.id() << 1) | u32::from(f.rtr())
        };
        self.ram[base] = (u32::from(flags.esi) << 31)
            | (u32::from(f.extended()) << 30)
            | (u32::from(f.rtr()) << 29)
            | id_bits;
        self.ram[base + 1] = index.map_or(1 << 31, |i| i << 24)
            | (u32::from(f.is_fd()) << 21)
            | (u32::from(flags.brs) << 20)
            | (u32::from(f.dlc()) << 16)
            | stamp;
        for (i, bytes) in f.data().chunks(4).enumerate() {
            let mut data = [0; 4];
            data[..bytes.len()].copy_from_slice(bytes);
            self.ram[base + 2 + i] = u32::from_le_bytes(data);
        }
    }
    pub fn inject(&mut self, now: u64, frame: CanFrame) {
        if self.ratio > 0.0
            && self.reg[CCCR] & INIT == 0
            && !(self.loopback() && self.reg[CCCR] & MON != 0)
            && (!frame.is_fd() || self.reg[CCCR] & FDOE != 0)
        {
            self.receive(&frame, u32::from(self.timestamp(now)));
        }
    }
    fn event(&mut self, f: &Flight) {
        if let Some(slot) = self.events.push(false) {
            self.ram[EVENT + 2 * slot] = f.header[0];
            self.ram[EVENT + 2 * slot + 1] = (f.header[1] & 0xff0f_0000)
                | (1 << 22)
                | (u32::from(f.frame.is_fd()) << 21)
                | (u32::from(f.frame.fd_flags().is_some_and(|flags| flags.brs)) << 20)
                | f.stamp;
            self.reg[IR] |= TEFN;
            if self.events.fill == 3 {
                self.reg[IR] |= TEFF;
            }
        } else {
            self.reg[IR] |= TEFL;
        }
    }
    pub fn take_packets(&mut self) -> Vec<CanPacket> {
        std::mem::take(&mut self.packets)
    }
    fn value(&self, r: usize, now: u64) -> u32 {
        match r {
            RXF0S => self.rx[0].status(self.reg[IR] & 4 != 0),
            RXF1S => self.rx[1].status(self.reg[IR] & 32 != 0),
            TXEFS => self.events.status(self.reg[IR] & TEFL != 0),
            TXFQS => {
                (3 - self.order.len() as u32)
                    | ((*self.order.first().unwrap_or(&self.put) as u32) << 8)
                    | ((self.put as u32) << 16)
                    | (u32::from(self.order.len() == 3) << 21)
            }
            PSR => {
                self.reg[PSR]
                    | if self.reg[CCCR] & INIT != 0 {
                        0
                    } else if self.flight.is_some() {
                        3 << 3
                    } else {
                        1 << 3
                    }
            }
            TSCV => u32::from(self.timestamp(now)),
            0..=CKDIV => self.reg[r],
            RAM_WORD..RAM_END => self.ram[r - RAM_WORD],
            // The U585 SVD specifies no values for the wrapper identification
            // words at 0x3f0..0x3fc. They and reserved holes read as zero.
            _ => 0,
        }
    }
    fn control(&mut self, v: u32, now: u64) {
        let old = self.reg[CCCR];
        self.sync_timestamp(now);
        let protected = 0xf3e4;
        let mut next = (if old & 3 == 3 && v & INIT != 0 {
            v
        } else {
            old
        }) & protected;
        if v & CSR != 0 {
            next |= CSR | 8 | INIT;
        }
        next |= v & INIT;
        if next & INIT != 0 && old & INIT != 0 {
            next |= v & CCE;
        }
        if next & TEST_MODE == 0 {
            self.reg[TEST] = 0;
        }
        if next & CCE != 0 && old & CCE == 0 {
            self.rx = Default::default();
            self.events = Ring::default();
            self.order.clear();
            self.put = 0;
            for r in [HPMS, RXF0A, RXF1A, TXBRP, TXBTO, TXBCF, TXEFA] {
                self.reg[r] = 0;
            }
        }
        if next & INIT != 0 {
            self.flight = None;
        }
        self.reg[CCCR] = next;
        self.start(now);
    }
}
impl MmioDevice for FdCan {
    fn access_limitation(&self, _: u32, value: Option<u32>, _: Access) -> Option<AccessLimitation> {
        (!self.bus_on && value.is_some()).then_some(AccessLimitation::ClockDisabledWrite)
    }
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        access::check(o, a, 0xc00)?;
        Ok(access::extract(
            self.value((o / 4) as usize, a.position),
            o,
            a.width,
        ))
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        let v = self.peek(o, a)?;
        match (o / 4) as usize {
            ECR => self.reg[ECR] &= !0xff0000,
            PSR => self.reg[PSR] = (self.reg[PSR] & !0x7800) | 0x707,
            _ => {}
        }
        Ok(v)
    }
    fn write(&mut self, o: u32, value: u32, a: Access) -> Result<Effects, AccessError> {
        access::check(o, a, 0xc00)?;
        if !self.bus_on {
            return Ok(Effects::default());
        }
        let r = (o / 4) as usize;
        let cmd = access::payload(value, o, a.width);
        let lanes = access::payload(u32::MAX, o, a.width);
        let v = (self.value(r, a.position) & !lanes) | cmd;
        let config = self.reg[CCCR] & 3 == 3;
        match r {
            CCCR => self.control(v, a.position),
            TEST if self.reg[CCCR] & TEST_MODE != 0 => self.reg[TEST] = v & 0x70,
            TSCV => {
                self.stamp_base = 0;
                self.stamp_epoch = a.position;
            }
            TOCV => self.reg[TOCV] = self.reg[TOCC] >> 16,
            IR => self.reg[IR] &= !(cmd & 0xff_ffff),
            IE => self.reg[IE] = v & 0xff_ffff,
            ILS => self.reg[ILS] = v & 127,
            ILE => self.reg[ILE] = v & 3,
            RXF0A | RXF1A | TXEFA if lanes & 0xff != 0 => {
                let ack = v & if r == TXEFA { 3 } else { 7 };
                self.reg[r] = ack;
                if r == TXEFA {
                    self.events.ack(ack as usize);
                } else {
                    self.rx[usize::from(r == RXF1A)].ack(ack as usize);
                }
            }
            TXBAR if self.reg[CCCR] & INIT == 0 => self.submit(cmd, a.position),
            TXBCR => self.cancel(cmd, a.position),
            TXBTIE | TXBCIE => self.reg[r] = v & 7,
            RAM_WORD..RAM_END => self.ram[r - RAM_WORD] = v,
            _ if config => {
                let mask = match r {
                    DBTP => 0x009f_1fff,
                    RWD => 0xff,
                    NBTP => 0xffff_ff7f,
                    TSCC => 0xf_0003,
                    TOCC => 0xffff_0007,
                    TDCR => 0x7f7f,
                    RXGFC => 0x0f3f_033f,
                    XIDAM => ID,
                    TXBC => 1 << 24,
                    CKDIV => 15,
                    _ => return Ok(Effects::default()),
                };
                self.reg[r] = v & mask;
                if r == TOCC {
                    self.reg[TOCV] = v >> 16;
                }
            }
            _ => {}
        }
        Ok(Effects::default())
    }
}
impl Timed for FdCan {
    fn next_deadline(&self) -> Option<u64> {
        if self.held {
            return None;
        }
        self.flight.as_ref()?.deadline
    }
    fn on_deadline(&mut self) -> Effects {
        if let Some(now) = self.next_deadline() {
            self.finish(now, true);
        }
        Effects::default()
    }
}
impl FdCan {
    fn finish(&mut self, now: u64, emit: bool) {
        if self.flight.is_some() {
            let f = self.flight.take().unwrap();
            let ack = std::mem::take(&mut self.acknowledged);
            let conflict = std::mem::take(&mut self.collision);
            if self.require_ack && !self.loopback() && !ack {
                self.transmit_error(now, f.slot, conflict);
                return;
            }
            if self.tec > 0 {
                self.tec -= 1;
                self.update_errors();
            }
            self.retire(f.slot);
            let bit = 1 << f.slot;
            self.reg[TXBTO] |= bit;
            if self.reg[TXBTIE] & bit != 0 {
                self.reg[IR] |= TC;
            }
            if f.header[1] & (1 << 23) != 0 {
                self.event(&f);
            }
            self.reg[PSR] &= !7;
            if self.loopback() {
                self.receive(&f.frame, f.stamp);
            }
            if emit && self.reg[CCCR] & MON == 0 {
                self.packets.push(CanPacket {
                    position: now,
                    frame: f.frame,
                });
            }
            self.start(now);
        }
    }
}
impl Resettable for FdCan {
    fn reset(&mut self, now: u64) {
        *self = Self {
            require_ack: self.require_ack,
            bus_on: self.bus_on,
            ratio: self.ratio,
            stamp_epoch: now,
            ..Self::default()
        };
    }
}
