//! STM32F4 dual bxCAN: APB registers, identifier filters and timed frame transfers.
use super::access;
use crate::{
    component::*,
    fabric::frame::{CanFrame, CanPacket},
};
use std::cmp::Reverse;
#[cfg(test)]
#[path = "bxcan_tests.rs"]
mod tests;

const FMR_RESET: u32 = 0x2a1c_0e01;
const BANK_MASK: u32 = 0x0fff_ffff;
const INRQ: u32 = 1;
const SLEEP: u32 = 2;
const TXFP: u32 = 4;
const RFLM: u32 = 8;
const AWUM: u32 = 32;
const SILM: u32 = 1 << 31;
const LBKM: u32 = 1 << 30;

#[derive(Clone, Debug)]
pub(crate) struct BxCanFilters {
    fmr: u32,
    mode: u32,
    scale: u32,
    fifo: u32,
    active: u32,
    banks: [[u32; 2]; 28],
}
impl Default for BxCanFilters {
    fn default() -> Self {
        Self {
            fmr: FMR_RESET,
            mode: 0,
            scale: 0,
            fifo: 0,
            active: 0,
            banks: Default::default(),
        }
    }
}
fn identifier(f: &CanFrame) -> u32 {
    (if f.extended() {
        (f.id() << 3) | 4
    } else {
        f.id() << 21
    }) | (u32::from(f.rtr()) << 1)
}
impl BxCanFilters {
    fn read(&self, o: u32) -> u32 {
        match o {
            0x200 => self.fmr,
            0x204 => self.mode,
            0x20c => self.scale,
            0x214 => self.fifo,
            0x21c => self.active,
            0x240..=0x31c => self.banks[((o - 0x240) / 8) as usize][((o / 4) & 1) as usize],
            _ => 0,
        }
    }
    fn write(&mut self, o: u32, v: u32) {
        let init = self.fmr & 1 != 0;
        match o {
            0x200 => self.fmr = (FMR_RESET & 0xffff_0000) | (v & 0x3f01),
            0x204 if init => self.mode = v & BANK_MASK,
            0x20c if init => self.scale = v & BANK_MASK,
            0x214 if init => self.fifo = v & BANK_MASK,
            0x21c => self.active = v & BANK_MASK,
            0x240..=0x31c => {
                let b = ((o - 0x240) / 8) as usize;
                if init || self.active & (1 << b) == 0 {
                    self.banks[b][((o / 4) & 1) as usize] = v;
                }
            }
            _ => {}
        }
    }
    fn acceptance(&self, master: bool, frame: &CanFrame) -> Option<(usize, u8)> {
        if self.fmr & 1 != 0 {
            return None;
        }
        let split = (((self.fmr >> 8) & 63) as usize).min(self.banks.len());
        let range = if master {
            0..split
        } else {
            split..self.banks.len()
        };
        let key = identifier(frame);
        let short =
            ((key >> 16) & 0xffe0) | ((key & 2) << 3) | ((key & 4) << 1) | ((key >> 18) & 7);
        let mut next = [0u8; 2];
        let mut winner = None;
        for b in range {
            let bit = 1 << b;
            let fifo = usize::from(self.fifo & bit != 0);
            let wide = self.scale & bit != 0;
            let list = self.mode & bit != 0;
            let slots = (if wide { 1 } else { 2 }) * (if list { 2 } else { 1 });
            let base = next[fifo];
            next[fifo] += slots;
            if self.active & bit == 0 {
                continue;
            }
            let [fr1, fr2] = self.banks[b];
            for k in 0..slots {
                let slot = usize::from(k);
                let matches = match (wide, list) {
                    (true, false) => (key ^ fr1) & fr2 == 0,
                    (true, true) => key == self.banks[b][slot],
                    (false, false) => {
                        let pair = self.banks[b][slot];
                        (short ^ pair) & (pair >> 16) == 0
                    }
                    (false, true) => {
                        short == ((self.banks[b][slot / 2] >> (16 * (slot % 2))) & 0xffff)
                    }
                };
                if matches {
                    let fmi = base + k;
                    let priority = (wide, list, Reverse(fmi));
                    if winner.is_none_or(|(old, _, _)| priority > old) {
                        winner = Some((priority, fifo, fmi));
                    }
                    break;
                }
            }
        }
        winner.map(|(_, fifo, fmi)| (fifo, fmi))
    }
}

// Physical slots retain bytes beyond the valid DLC when reused.
#[derive(Clone, Debug, Default)]
struct Fifo {
    ram: [[u32; 4]; 3],
    head: usize,
    count: usize,
    flags: u32,
}
impl Fifo {
    fn push(&mut self, f: &CanFrame, fmi: u8, locked: bool) {
        let tail = if self.count == 3 {
            self.flags |= 0x10;
            if locked {
                return;
            }
            (self.head + 2) % 3
        } else {
            let tail = (self.head + self.count) % 3;
            self.count += 1;
            if self.count == 3 {
                self.flags |= 8;
            }
            tail
        };
        let words = &mut self.ram[tail];
        words[0] = identifier(f);
        words[1] = u32::from(f.dlc()) | (u32::from(fmi) << 8);
        for (i, &byte) in f.data().iter().enumerate() {
            let shift = (i % 4) * 8;
            let word = &mut words[2 + i / 4];
            *word = (*word & !(255 << shift)) | (u32::from(byte) << shift);
        }
    }
    fn command(&mut self, v: u32) {
        self.flags &= !(v & 0x18);
        if v & 0x20 != 0 && self.count != 0 {
            self.head = (self.head + 1) % 3;
            self.count -= 1;
            self.flags &= !8;
        }
    }
}
#[derive(Clone, Debug, Default)]
struct Mailbox {
    words: [u32; 4],
    order: u64,
}
impl Mailbox {
    fn pending(&self) -> bool {
        self.words[0] & 1 != 0
    }
    fn dlc(&self) -> u8 {
        (self.words[1] as u8 & 15).min(8)
    }
    fn frame(&self) -> CanFrame {
        let tir = self.words[0];
        let extended = tir & 4 != 0;
        let rtr = tir & 2 != 0;
        let id = tir >> if extended { 3 } else { 21 };
        let dlc = self.dlc();
        let data = self.words[2..]
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .take(if rtr { 0 } else { usize::from(dlc) })
            .collect();
        CanFrame::new(id, extended, rtr, dlc, data).expect("valid mailbox fields")
    }
}

#[derive(Clone, Debug)]
pub struct BxCan {
    master: bool,
    clock_on: bool,
    pclk_div: u64,
    filters: BxCanFilters,
    filter_dirty: bool,
    mcr: u32,
    msr: u32,
    ier: u32,
    esr: u32,
    btr: u32,
    completion: u32,
    tx: [Mailbox; 3],
    sequence: u64,
    // While gated, keep the pending transfer and its remaining APB cycles.
    flight: Option<(usize, u64)>,
    fifo: [Fifo; 2],
    packets: Vec<CanPacket>,
}
impl BxCan {
    pub fn new(master: bool) -> Self {
        Self {
            master,
            clock_on: false,
            pclk_div: 1,
            filters: Default::default(),
            filter_dirty: master,
            mcr: 0x10002,
            msr: 0xc02,
            ier: 0,
            esr: 0,
            btr: 0x0123_0000,
            completion: 0,
            tx: Default::default(),
            sequence: 0,
            flight: None,
            fifo: Default::default(),
            packets: vec![],
        }
    }
    pub(crate) fn take_filter_update(&mut self) -> Option<BxCanFilters> {
        std::mem::take(&mut self.filter_dirty).then(|| self.filters.clone())
    }
    pub(crate) fn set_filters(&mut self, filters: BxCanFilters) {
        self.filters = filters;
    }
    pub fn set_clock(&mut self, on: bool, div: u64, now: u64) {
        let div = div.max(1);
        if (on, div) == (self.clock_on, self.pclk_div) {
            return;
        }

        if let Some((_, time)) = &mut self.flight {
            let ticks = if self.clock_on {
                time.saturating_sub(now).div_ceil(self.pclk_div)
            } else {
                *time
            };
            *time = if on {
                now.saturating_add(ticks.saturating_mul(div))
            } else {
                ticks
            };
        }
        self.clock_on = on;
        self.pclk_div = div;
        self.start(now);
    }
    fn priority(&self, m: usize) -> (u64, u32, bool, u32, bool, usize) {
        let tx = &self.tx[m];
        let tir = tx.words[0];
        let ide = tir & 4 != 0;
        (
            if self.mcr & TXFP != 0 { tx.order } else { 0 },
            tir >> 21,
            ide,
            if ide { (tir >> 3) & 0x3ffff } else { 0 },
            tir & 2 != 0,
            m,
        )
    }
    fn tsr(&self) -> u32 {
        let mut empty = 0u32;
        for m in 0..3 {
            if !self.tx[m].pending() {
                empty |= 1 << m;
            }
        }
        if empty != 0 {
            self.completion | (empty << 26) | (empty.trailing_zeros() << 24)
        } else {
            let low = (0..3).max_by_key(|&m| self.priority(m)).unwrap();
            self.completion | ((low as u32) << 24) | (1 << (29 + low))
        }
    }
    fn start(&mut self, now: u64) {
        if !self.clock_on || self.msr & 3 != 0 || self.flight.is_some() {
            return;
        }
        let Some(m) = (0..3)
            .filter(|&m| self.tx[m].pending())
            .min_by_key(|&m| self.priority(m))
        else {
            return;
        };

        let tx = &self.tx[m];
        let bits = if tx.words[0] & 4 != 0 { 67 } else { 47 } + 8 * u64::from(tx.dlc());
        let quanta = 3 + ((self.btr >> 16) & 15) + ((self.btr >> 20) & 7);
        let ticks = bits * u64::from(quanta) * u64::from(1 + (self.btr & 1023));
        self.flight = Some((m, now.saturating_add(self.pclk_div.saturating_mul(ticks))));
    }
    fn receive_frame(&mut self, frame: &CanFrame) {
        if let Some((fifo, fmi)) = self.filters.acceptance(self.master, frame) {
            self.fifo[fifo].push(frame, fmi, self.mcr & RFLM != 0);
        }
    }
    pub fn inject(&mut self, now: u64, frame: CanFrame) {
        if frame.is_fd() || !self.clock_on || self.msr & INRQ != 0 {
            return;
        }
        if self.msr & SLEEP != 0 {
            self.msr |= 8;
            if self.mcr & AWUM == 0 {
                return;
            }
            self.mcr &= !SLEEP;
            self.msr &= !SLEEP;
            self.start(now);
        }
        self.receive_frame(&frame);
    }
    pub fn take_packets(&mut self) -> Vec<CanPacket> {
        std::mem::take(&mut self.packets)
    }
    pub fn irq_ports(&self) -> u8 {
        4
    }
    pub fn irq_port(&self, port: u8) -> bool {
        match port {
            0 => self.ier & 1 != 0 && self.completion & 0x10101 != 0,
            1 | 2 => {
                let f = &self.fifo[usize::from(port - 1)];
                let en = self.ier >> (1 + 3 * (port - 1));
                (en & 1 != 0 && f.count > 0)
                    || (en & 2 != 0 && f.flags & 8 != 0)
                    || (en & 4 != 0 && f.flags & 16 != 0)
            }
            3 => self.ier & ((self.msr & 0x1c) << 13) != 0,
            _ => false,
        }
    }
    fn reg(&self, o: u32) -> u32 {
        match o {
            0 => self.mcr,
            4 => self.msr | (u32::from(self.flight.is_some()) << 8),
            8 => self.tsr(),
            12 | 16 => {
                let f = &self.fifo[((o - 12) / 4) as usize];
                f.count as u32 | f.flags
            }
            20 => self.ier,
            24 => self.esr,
            28 => self.btr,
            0x180..=0x1ac => self.tx[((o - 0x180) / 16) as usize].words[((o / 4) & 3) as usize],
            0x1b0..=0x1cc => {
                let f = &self.fifo[((o - 0x1b0) / 16) as usize];
                f.ram[f.head][((o / 4) & 3) as usize]
            }
            0x200..=0x31c if self.master => self.filters.read(o),
            0x200 => FMR_RESET,
            _ => 0,
        }
    }
    fn core_reset(&mut self) {
        let filters = std::mem::take(&mut self.filters);
        let (on, div) = (self.clock_on, self.pclk_div);

        *self = Self::new(self.master);

        self.filters = filters;
        self.clock_on = on;
        self.pclk_div = div;
    }
    fn command_tsr(&mut self, v: u32, now: u64) {
        for m in 0..3 {
            let shift = m * 8;
            if v & (1 << shift) != 0 {
                self.completion &= !(15 << shift);
            }
            if v & (128 << shift) != 0 && self.tx[m].pending() {
                self.tx[m].words[0] &= !1;
                self.completion |= 1 << shift;
                if self.flight.is_some_and(|(active, _)| active == m) {
                    self.flight = None;
                }
            }
        }
        self.start(now);
    }
}
impl MmioDevice for BxCan {
    fn access_limitation(&self, _: u32, value: Option<u32>, _: Access) -> Option<AccessLimitation> {
        (!self.clock_on && value.is_some()).then_some(AccessLimitation::ClockDisabledWrite)
    }
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        access::check(o, a, 0x400)?;
        Ok(access::extract(self.reg(o & !3), o, a.width))
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        self.peek(o, a)
    }
    fn write(&mut self, o: u32, value: u32, a: Access) -> Result<Effects, AccessError> {
        access::check(o, a, 0x400)?;
        if !self.clock_on {
            return Ok(Effects::default());
        }
        let cmd = access::payload(value, o, a.width);
        let mask = access::payload(!0, o, a.width);
        let o = o & !3;
        let v = (self.reg(o) & !mask) | cmd;
        match o {
            0 if cmd & (1 << 15) != 0 => self.core_reset(),
            0 => {
                self.mcr = v & 0x100ff;
                let mode = if v & INRQ != 0 { INRQ } else { v & SLEEP };
                if mode == SLEEP && self.msr & SLEEP == 0 {
                    self.msr |= 16;
                }
                self.msr = (self.msr & !3) | mode;
                if mode != 0 {
                    self.flight = None;
                } else {
                    self.start(a.position);
                }
            }
            4 => self.msr &= !(cmd & 0x1c),
            8 => self.command_tsr(cmd, a.position),
            12 | 16 => self.fifo[((o - 12) / 4) as usize].command(cmd),
            20 => self.ier = v & 0x38f7f,
            24 => self.esr = v & 0x70,
            28 if self.msr & INRQ != 0 => self.btr = v & 0xc37f_03ff,
            0x180..=0x1ac => {
                let m = ((o - 0x180) / 16) as usize;
                let reg = ((o / 4) & 3) as usize;
                if !self.tx[m].pending() {
                    self.tx[m].words[reg] = if reg == 1 { v & 0x10f } else { v };
                    if reg == 0 && v & 1 != 0 {
                        self.tx[m].order = self.sequence;
                        self.sequence += 1;
                        self.completion &= !(15 << (m * 8));
                        self.start(a.position);
                    }
                }
            }
            0x200..=0x31c if self.master => {
                let old = self.filters.read(o);
                self.filters.write(o, v);
                self.filter_dirty |= old != self.filters.read(o);
            }
            _ => {}
        }
        Ok(Effects::default())
    }
}
impl Timed for BxCan {
    fn next_deadline(&self) -> Option<u64> {
        self.flight.filter(|_| self.clock_on).map(|(_, at)| at)
    }
    fn on_deadline(&mut self) -> Effects {
        if let Some(now) = self.next_deadline() {
            let (m, _) = self.flight.take().unwrap();
            self.tx[m].words[0] &= !1;
            self.completion |= 3 << (8 * m);
            let frame = self.tx[m].frame();
            if self.btr & LBKM != 0 {
                self.receive_frame(&frame);
            }
            if self.btr & SILM == 0 {
                self.packets.push(CanPacket {
                    position: now,
                    frame,
                });
            }
            self.start(now);
        }
        Effects::default()
    }
}
impl Resettable for BxCan {
    fn reset(&mut self, _: u64) {
        self.core_reset();
        if self.master {
            self.filters = BxCanFilters::default();
        }
    }
}
