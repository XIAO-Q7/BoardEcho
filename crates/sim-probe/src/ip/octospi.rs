//! Indirect SDR serial controller. Protocol data crosses an explicit board
//! endpoint at a scheduled deadline; no JEDEC data lives in this IP.
use super::access;
use crate::component::*;
use std::collections::VecDeque;
/// The peripheral owns transfer timing, the board endpoint owns protocol data.
pub(crate) trait SerialMemory {
    fn byte(&self, op: u8, addr: u32, index: u32) -> u8;
    fn command(&mut self, op: u8, addr: u32, data: Vec<u8>, now: u64, hz: u64);
}
const TE: u32 = 1;
const TC: u32 = 2;
const FT: u32 = 4;
const SM: u32 = 8;
const BUSY: u32 = 32;
const DELAY: u32 = 0x400;
#[derive(Clone, Debug)]
pub struct OctoSpi {
    r: [u32; 129],
    flags: u32,
    ratio: f64,
    enabled: bool,
    fifo: VecDeque<u8>,
    tx: Vec<u8>,
    sent: u32,
    left: u32,
    due: Option<u64>,
    pause: Option<u64>,
    gated: Option<(u64, f64)>,
    dcr: u32,
    cfg: u32,
    measure: Option<u64>,
    rejected: bool,
}
impl Default for OctoSpi {
    fn default() -> Self {
        Self {
            r: [0; 129],
            flags: 0,
            ratio: 0.,
            enabled: false,
            fifo: VecDeque::new(),
            tx: vec![],
            sent: 0,
            left: 0,
            due: None,
            pause: None,
            gated: None,
            dcr: 0,
            cfg: 0,
            measure: None,
            rejected: false,
        }
    }
}
impl OctoSpi {
    fn reg(&self, o: usize) -> u32 {
        self.r[o / 4]
    }
    fn mode(&self) -> u32 {
        self.reg(0) >> 28 & 3
    }
    fn ccr(&self) -> u32 {
        self.reg(0x100)
    }
    fn lanes(&self) -> u32 {
        match self.ccr() >> 24 & 7 {
            1 => 1,
            2 => 2,
            3 => 4,
            4 => 8,
            _ => 0,
        }
    }
    fn period(&self) -> f64 {
        self.ratio * f64::from(1 + (self.reg(12) & 255))
    }
    fn ticks(&self, cycles: u32) -> u64 {
        ((f64::from(cycles) * self.period()).ceil() as u64).max(1)
    }
    fn active(&self) -> bool {
        self.enabled && self.ratio > 0. && self.reg(0) & 1 != 0
    }
    fn schedule(&mut self, now: u64, cycles: u32) {
        self.due = now.checked_add(self.ticks(cycles));
        if self.due.is_none() {
            self.fail();
        }
    }
    pub(crate) fn clock(&mut self, on: bool, ratio: f64, now: u64) {
        if self.enabled == on && self.ratio == ratio {
            return;
        }
        let running = on && ratio > 0.;
        if let Some(d) = self.due.take() {
            self.gated = Some((d.saturating_sub(now), self.ratio));
        }
        if running {
            if let Some((left, prior)) = self.gated.take() {
                let n = if prior > 0. {
                    (left as f64 * ratio / prior).ceil() as u64
                } else {
                    left
                };
                self.due = now.checked_add(n.max(1));
            }
        } else {
            self.measure = None;
        }
        self.enabled = on;
        self.ratio = ratio;
        if running {
            self.calibrate(now);
        }
    }
    fn calibrate(&mut self, now: u64) {
        self.measure = None;
        if self.active() && self.dcr & 3 == 3 && self.reg(8) & 2 != 0 {
            self.cfg &= 0x7f0f;
            self.measure = now.checked_add(self.ticks(12));
        }
    }
    fn abort(&mut self) {
        self.due = None;
        self.pause = None;
        self.gated = None;
        self.left = 0;
        self.sent = 0;
        self.fifo.clear();
        self.tx.clear();
    }
    fn fail(&mut self) {
        self.abort();
        self.flags |= TE;
        self.rejected = true;
    }
    fn begin(&mut self, now: u64) {
        if self.mode() == 3 {
            return;
        }
        if !self.active() || self.due.is_some() || self.gated.is_some() {
            self.fail();
            return;
        }
        let c = self.ccr();
        let lines = self.lanes();
        let addressed = c >> 8 & 7 != 0;
        // Single SDR instruction/address phases. Reject unsupported DTR,
        // alternate bytes, wide instructions and invalid bus widths.
        if c & 0x3f != 1
            || c & 0x28070f00 != (u32::from(addressed) << 8)
            || !matches!(c >> 24 & 7, 0 | 1 | 3)
        {
            self.fail();
            return;
        }
        let addr_bits = if addressed {
            8 * (1 + ((c >> 12) & 3))
        } else {
            0
        };
        let mut cycles = 8 + addr_bits + (self.reg(0x108) & 31);
        self.sent = 0;
        self.pause = None;
        self.tx.clear();
        self.fifo.clear();
        self.left = if lines == 0 {
            0
        } else {
            self.reg(0x40).saturating_add(1)
        };
        if self.left > 0 && self.mode() == 0 && self.left > 256
            || self.mode() == 2 && !(1..=4).contains(&self.left)
        {
            self.fail();
            return;
        }
        if lines != 0 {
            cycles += 8 / lines;
        }
        if self.mode() == 0 && self.left > 0 {
            self.pause = Some(self.ticks(cycles));
        } else {
            self.schedule(now, cycles);
        }
    }
    fn status(&self) -> u32 {
        let count = self.fifo.len() as u32;
        let threshold = 1 + ((self.reg(0) >> 8) & 31);
        let ft = match self.mode() {
            0 => self.left > count && 32 - count >= threshold,
            1 => count >= threshold || (count != 0 && self.flags & TC != 0),
            _ => false,
        };
        self.flags
            | (count << 8)
            | if ft { FT } else { 0 }
            | if self.due.is_some()
                || self.gated.is_some()
                || self.pause.is_some()
                || self.left != 0
            {
                BUSY
            } else {
                0
            }
    }
    pub(crate) fn dma_request(&self) -> bool {
        self.active() && self.reg(0) & 4 != 0 && self.status() & FT != 0
    }
    pub(crate) fn mapped(&self) -> Option<(u64, u32)> {
        if !self.active()
            || self.mode() != 3
            || self.reg(0x110) != 3
            || self.ccr() != 0x01002101
            || self.reg(0x108) & 31 != 0
        {
            return None;
        }
        Some((1u64 << (((self.reg(8) >> 16) & 31) + 1), 1))
    }
    pub(crate) fn lines(&self) -> u32 {
        self.lanes().max(1)
    }
    pub(crate) fn transfer_due(&self, t: u64) -> bool {
        self.due == Some(t)
    }
    pub(crate) fn shift(&mut self, now: u64, hz: u64, mut peer: Option<&mut impl SerialMemory>) {
        self.due = None;
        let op = self.reg(0x110) as u8;
        let address = self.reg(0x48);
        let lines = self.lanes().max(1);
        if self.mode() == 2 {
            let value = (0..self.left).fold(0u32, |v, i| {
                v | (u32::from(peer.as_ref().map_or(255, |n| n.byte(op, address, i))) << (8 * i))
            });
            let mask = self.reg(0x80);
            let diff = (value ^ self.reg(0x88)) & mask;
            let hit = if self.reg(0) & (1 << 23) != 0 {
                diff != mask
            } else {
                diff == 0
            };
            if hit {
                self.flags |= SM;
            }
            if hit && self.reg(0) & (1 << 22) != 0 {
                self.left = 0;
            } else {
                self.schedule(now, 8 + 8 * self.left + (self.reg(0x90) & 65535));
            }
            return;
        }
        if self.left > 0 {
            if self.mode() == 1 {
                let byte = peer
                    .as_ref()
                    .map_or(255, |n| n.byte(op, address, self.sent));
                self.fifo.push_back(byte);
            } else if let Some(byte) = self.fifo.pop_front() {
                self.tx.push(byte);
            } else {
                self.fail();
                return;
            }
            self.sent += 1;
            self.left -= 1;
        }
        if self.left == 0 {
            if self.mode() == 0 {
                if let Some(n) = peer.take() {
                    n.command(op, address, std::mem::take(&mut self.tx), now, hz);
                }
            }
            self.flags |= TC;
        } else if (self.mode() == 0 && self.fifo.is_empty()) || self.fifo.len() == 32 {
            self.pause = Some(self.ticks(8 / lines));
        } else {
            self.schedule(now, 8 / lines);
        }
    }
    fn resume(&mut self, now: u64) {
        if self.active() && self.due.is_none() {
            if let Some(n) = self.pause.take() {
                self.due = now.checked_add(n);
            }
        }
    }
}
impl Resettable for OctoSpi {
    fn reset(&mut self, _: u64) {
        *self = Self::default();
    }
}
impl IrqSource for OctoSpi {
    fn irq_level(&self) -> bool {
        self.enabled && self.reg(0) >> 16 & self.status() & 31 != 0
    }
}
impl Timed for OctoSpi {
    fn next_deadline(&self) -> Option<u64> {
        self.due.into_iter().chain(self.measure).min()
    }
    fn on_deadline(&mut self) -> Effects {
        // Data deadlines are dispatched by the fabric with the selected endpoint.
        if self.measure.is_some() && self.measure == self.next_deadline() {
            self.measure = None;
            // Functional delay-line sampler: a deterministic virtual tap, not a physical calibration.
            let unit = 1 + ((self.cfg >> 8) & 127);
            let taps = (128 / unit).clamp(1, 12);
            self.cfg = (self.cfg & 0x7f0f) | (((1 << taps) - 1) << 16) | 0x80000000;
        }
        Effects::default()
    }
}
impl MmioDevice for OctoSpi {
    fn dma_effect_phase(&self) -> DmaEffectPhase {
        DmaEffectPhase::CpuRetirement
    }
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        access::check(o, a, 0x408)?;
        if !self.enabled {
            return Ok(0);
        }
        let v = match o & !3 {
            0x20 => self.status(),
            0x24 => 0,
            0x50 => {
                return Ok(self
                    .fifo
                    .iter()
                    .take(access::bytes(a.width) as usize)
                    .enumerate()
                    .fold(0, |v, (i, b)| v | (u32::from(*b) << (8 * i))))
            }
            DELAY => self.dcr,
            0x404 => self.cfg,
            off => *self
                .r
                .get(off as usize / 4)
                .ok_or(AccessError::UnknownRegister(o))?,
        };
        Ok(access::extract(v, o, a.width))
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        let v = self.peek(o, a)?;
        if o & !3 == 0x50 && self.enabled && self.mode() == 1 {
            for _ in 0..access::bytes(a.width) {
                self.fifo.pop_front();
            }
            self.resume(a.position);
        }
        Ok(v)
    }
    fn write(&mut self, o: u32, v: u32, a: Access) -> Result<Effects, AccessError> {
        access::check(o, a, 0x408)?;
        self.rejected = false;
        if !self.enabled {
            return Ok(Effects::default());
        }
        let off = o & !3;
        let t = a.position;
        let bits = access::payload(v, o, a.width);
        // Never reinterpret a command in flight, including a stalled FIFO.
        let staged =
            self.mode() == 0 && self.sent == 0 && self.fifo.is_empty() && self.pause.is_some();
        if self.status() & BUSY != 0 && !staged && !matches!(off, 0 | 0x24 | 0x50 | DELAY | 0x404) {
            self.rejected = true;
            return Ok(Effects::default());
        }
        let val = (self.peek(
            off,
            Access {
                position: t,
                width: Width::Word,
            },
        )? & !access::payload(u32::MAX, o, a.width))
            | bits;
        match off {
            DELAY => {
                self.dcr = val & 3;
                self.calibrate(t);
            }
            0x404 => {
                self.cfg = val & 0x7f0f;
                self.calibrate(t);
            }
            0 => {
                if bits & 2 != 0 || val & 1 == 0 {
                    self.abort();
                    self.r[0] = val & !0x30000002;
                    self.measure = None;
                } else {
                    let mode = (val >> 28) & 3;
                    if mode != self.mode() && self.status() & BUSY != 0 {
                        if !staged {
                            self.rejected = true;
                            return Ok(Effects::default());
                        }
                        // HAL configures indirect write before reissuing IR/AR for read.
                        self.abort();
                    }
                    self.r[0] = val & 0x30df1fcf;
                    if mode == 3 && self.mapped().is_none() {
                        self.fail();
                    }
                }
            }
            0x20 => self.rejected = true,
            0x24 => self.flags &= !(bits & 0x1b),
            0x50 => {
                let n = access::bytes(a.width) as usize;
                if self.mode() != 0
                    || self.fifo.len() + n > 32
                    || self.fifo.len() + n > self.left as usize
                {
                    self.fail();
                } else {
                    self.fifo.extend(&v.to_le_bytes()[..n]);
                    self.resume(t);
                }
            }
            _ => {
                self.r[off as usize / 4] = val;
                if off == 0x110 && self.ccr() & 0x700 == 0 || off == 0x48 && self.ccr() & 0x700 != 0
                {
                    self.begin(t);
                }
                if off == 8 || off == 12 {
                    self.calibrate(t);
                }
            }
        }
        Ok(Effects::default())
    }
    fn access_limitation(&self, o: u32, v: Option<u32>, _: Access) -> Option<AccessLimitation> {
        if !self.enabled && v.is_some() {
            return Some(AccessLimitation::ClockDisabledWrite);
        }
        if self.rejected && v.is_some() {
            return Some(AccessLimitation::WriteProtected);
        }
        (!matches!(
            o & !3,
            0 | 8
                | 12
                | 0x20
                | 0x24
                | 0x40
                | 0x48
                | 0x50
                | 0x80
                | 0x88
                | 0x90
                | 0x100
                | 0x108
                | 0x110
                | DELAY
                | 0x404
        ))
        .then_some(AccessLimitation::RegisterStoredOnly)
    }
}
