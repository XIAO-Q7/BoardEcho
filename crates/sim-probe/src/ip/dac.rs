//! F4 DAC and U5 DAC1 algorithms adapted from project-owned legacy ip/dac.rs.
use crate::component::*;
use std::collections::BTreeMap;
#[cfg(test)]
#[path = "dac_tests.rs"]
mod tests;
const SR_RDY: [u32; 2] = [1 << 11, 1 << 27];
#[derive(Clone, Debug)]
pub struct Dac {
    v1: bool,
    cr: u32,
    dhr: [u32; 2],
    dor: [u32; 2],
    sr: u32,
    ccr: u32,
    mcr: u32,
    regs: BTreeMap<u32, u32>,
    lfsr: [u32; 2],
    tri: [(u32, bool); 2],
    vref: f64,
    otrim: [u32; 2],
    clock: bool,
    ready: [bool; 2],
    pending: [Option<u64>; 2],
    paused: Option<u64>,
    external: u16,
    request: [bool; 2],
    latched: [Option<u32>; 2],
}
impl Dac {
    pub fn new(v1: bool, vref: f64, otrim: [u32; 2]) -> Self {
        let mut d = Self {
            v1,
            cr: 0,
            dhr: [0; 2],
            dor: [0; 2],
            sr: 0,
            ccr: 0,
            mcr: 0,
            regs: BTreeMap::new(),
            lfsr: [0xaaa; 2],
            tri: [(0, false); 2],
            vref,
            otrim,
            clock: true,
            ready: [false; 2],
            pending: [None; 2],
            paused: None,
            external: 0,
            request: [false; 2],
            latched: [None; 2],
        };
        d.reset(0);
        d
    }
    pub(crate) fn clock_at(&mut self, on: bool, now: u64) {
        if self.external != 0 && self.clock != on {
            if !on {
                self.paused = Some(now);
            } else if let Some(t) = self.paused.take() {
                for due in self.pending.iter_mut().flatten() {
                    *due = due.saturating_add(now.saturating_sub(t));
                }
            }
        }
        self.set_clock(on);
    }
    pub fn set_clock(&mut self, on: bool) {
        self.clock = on;
    }
    pub(crate) fn connect_trigger(&mut self, sel: u8) {
        self.external |= 1 << sel;
    }
    pub(crate) fn dma_request(&self, port: u8) -> bool {
        self.clock && self.request[usize::from(port)]
    }
    pub(crate) fn trigger(&mut self, sel: u8, now: u64) {
        if !self.clock || self.external & (1 << sel) == 0 {
            return;
        }
        for ch in 0..2 {
            if !self.en(ch) || !self.ten(ch) || self.tsel(ch) != u32::from(sel) {
                continue;
            }
            let s = Self::sh(ch);
            if self.request[ch] {
                self.sr |= 1 << (13 + s);
                self.request[ch] = false;
                self.cr &= !(1 << (12 + s));
            }
            // Capture the old DHR before requesting its replacement. A DMA
            // store during the pipeline must not change this conversion.
            if self.pending[ch].is_none() {
                self.latched[ch] = Some(self.dhr[ch]);
                self.pending[ch] = now.checked_add(3);
                self.request[ch] = self.cr & (1 << (12 + s)) != 0;
            }
        }
    }
    pub fn output(&self, ch: u8) -> Option<f64> {
        let ch = usize::from(ch);
        if ch >= 2 || !self.clock || !self.en(ch) || (!self.v1 && matches!(self.mode(ch), 3 | 7)) {
            return None;
        }
        let code = if !self.v1 && self.external == 0 && self.pending[ch].is_some() {
            self.dhr[ch] & 0xfff
        } else {
            self.dor[ch]
        };
        Some(f64::from(code) / 4096.0 * self.vref)
    }
    fn sh(ch: usize) -> u32 {
        16 * ch as u32
    }
    fn en(&self, ch: usize) -> bool {
        self.cr & (1 << Self::sh(ch)) != 0
    }
    fn ten(&self, ch: usize) -> bool {
        self.cr & ((if self.v1 { 4 } else { 2 }) << Self::sh(ch)) != 0
    }
    fn tsel(&self, ch: usize) -> u32 {
        if self.v1 {
            (self.cr >> (Self::sh(ch) + 3)) & 7
        } else {
            (self.cr >> (Self::sh(ch) + 2)) & 15
        }
    }
    fn wave(&self, ch: usize) -> u32 {
        (self.cr >> (Self::sh(ch) + 6)) & 3
    }
    fn mamp(&self, ch: usize) -> u32 {
        (self.cr >> (Self::sh(ch) + 8)) & 0xf
    }
    fn mode(&self, ch: usize) -> u32 {
        (self.mcr >> Self::sh(ch)) & 7
    }
    /// DHR -> DOR (immediately without trigger; on a trigger with wave generation).
    fn transfer(&mut self, ch: usize, trigger: bool) {
        let base = self.dhr[ch] & 0xfff;
        let add = if trigger {
            let m = (2u32 << self.mamp(ch).min(11)) - 1; // MAMP = n: mask / amplitude 2^(n+1) - 1
            match self.wave(ch) {
                1 if self.v1 => {
                    let l = self.lfsr[ch];
                    let fb = (l ^ (l >> 1) ^ (l >> 4) ^ (l >> 6)) & 1;
                    self.lfsr[ch] = ((l >> 1) | (fb << 11)).max(1);
                    l & m
                }
                1 => {
                    // LFSR (RM0456 Figure 312): x12 + x6 + x4 + x + 1, shift left; anti lock-up
                    let l = self.lfsr[ch];
                    let fb = ((l >> 11) ^ (l >> 5) ^ (l >> 3) ^ l) & 1;
                    let mut n = ((l << 1) | fb) & 0xfff;
                    if n == 0 {
                        n = 1;
                    }
                    self.lfsr[ch] = n;
                    n & m
                }
                2 | 3 => {
                    // measured sequence DHR + 0, 1, 2, ...: the counter value is added, then it
                    // steps (up to the amplitude, down to 0, ...)
                    let (c, up) = &mut self.tri[ch];
                    let out = *c;
                    if *up {
                        if *c < m {
                            *c += 1
                        } else {
                            *up = false;
                            *c -= 1
                        }
                    } else if *c > 0 {
                        *c -= 1
                    } else {
                        *up = true;
                        *c += 1
                    }
                    out
                }
                _ => 0,
            }
        } else {
            0
        };
        self.dor[ch] = (base + add).min(0xfff);
    }
    fn write_dhr(&mut self, ch: usize, v: u32, now: u64) {
        self.request[ch] = false;
        self.dhr[ch] = v & 0xfff;
        if !self.ten(ch) {
            // DHR -> DOR one dac_hclk cycle later (RM0456 35.4.6) plus the bus: measured, a DOR
            // read by the very next instruction still shows the old value, the one after the new
            self.pending[ch] = now.checked_add(2);
        }
    }
    fn settle(&mut self, now: u64) {
        for ch in 0..2 {
            if self.pending[ch].is_some_and(|t| t <= now) {
                self.pending[ch] = None;
                if let Some(sample) = self.latched[ch].take() {
                    let next = self.dhr[ch];
                    self.dhr[ch] = sample;
                    self.transfer(ch, true);
                    self.dhr[ch] = next;
                } else {
                    self.transfer(ch, false);
                }
            }
        }
    }
    fn image(&self, off: u32) -> u32 {
        match off {
            0x00 => self.cr,
            0x08 => self.dhr[0],
            0x0c => self.dhr[0] << 4,
            0x10 => self.dhr[0] >> 4,
            0x14 => self.dhr[1],
            0x18 => self.dhr[1] << 4,
            0x1c => self.dhr[1] >> 4,
            0x20 => self.dhr[0] | (self.dhr[1] << 16),
            0x24 => (self.dhr[0] << 4) | (self.dhr[1] << 20),
            0x28 => (self.dhr[0] >> 4) | ((self.dhr[1] >> 4) << 8),
            0x2c => self.dor[0],
            0x30 => self.dor[1],
            0x34 if self.v1 => self.sr & 0x2000_2000,
            0x38.. if self.v1 => 0,
            0x34 => {
                let mut s = self.sr & !(SR_RDY[0] | SR_RDY[1] | (1 << 14) | (1 << 30));
                for (ch, flag) in SR_RDY.iter().enumerate() {
                    // DACxRDY: set when the channel is first enabled and kept after EN = 0
                    // (measured: DAC_SR = 0x800 after EN1 = 0, m5_adc off)
                    if self.ready[ch] {
                        s |= flag;
                    }
                    // CAL_FLAG: output above the trimmed reference -- 1 once OTRIM reaches the
                    // factory value (HAL trimming loop converges to it)
                    let o = (self.ccr >> Self::sh(ch)) & 0x1f;
                    if self.cr & (1 << (Self::sh(ch) + 14)) != 0 && o >= self.otrim[ch] {
                        s |= 1 << (Self::sh(ch) + 14);
                    }
                }
                s
            }
            0x38 => self.ccr,
            0x3c => self.mcr,
            _ => *self.regs.get(&off).unwrap_or(&0),
        }
    }
}

impl MmioDevice for Dac {
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        super::access::check(o, a, 0x400)?;
        Ok(super::access::extract(self.image(o & !3), o, a.width))
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        self.peek(o, a)
    }
    fn write(&mut self, o: u32, v: u32, a: Access) -> Result<Effects, AccessError> {
        super::access::check(o, a, 0x400)?;
        if !self.clock {
            return Ok(Effects::default());
        }
        let v = super::access::payload(v, o, a.width);
        let off = o & !3;
        // Merge stored F4 register lanes, but never merge strobes or W1C flags.
        let v = if self.v1 && matches!(off, 0 | 0x08..=0x28) {
            v | (self.image(off) & !super::access::payload(!0, o, a.width))
        } else {
            v
        };
        let now = a.position;
        match off {
            0x00 => {
                for ch in 0..2 {
                    let s = Self::sh(ch);
                    if (v >> (s + 6)) & 3 == 0 {
                        self.tri[ch] = (0, true);
                        self.lfsr[ch] = 0xaaa;
                    }
                    if self.external != 0 && (v >> s) & 0x1003 != 0x1003 {
                        self.request[ch] = false;
                    }
                    if self.external != 0 && v & (1 << s) == 0 && self.latched[ch].take().is_some()
                    {
                        self.pending[ch] = None;
                    }
                    if v & (1 << s) != 0 {
                        self.ready[ch] = true;
                    }
                }
                self.cr = if self.v1 { v & 0x3fff_3fff } else { v };
            }
            0x04 => {
                for ch in 0..2 {
                    if v & (1 << ch) != 0
                        && self.ten(ch)
                        && self.tsel(ch) == if self.v1 { 7 } else { 0 }
                    {
                        // the output follows the trigger: the triangle counter is added on the
                        // next trigger (measured: first DOR = DHR + 0, then +1, +2, ...)
                        self.transfer(ch, true);
                    }
                }
            }
            0x08 => self.write_dhr(0, v, now),
            0x0c => self.write_dhr(0, v >> 4, now),
            0x10 => self.write_dhr(0, (v & 0xff) << 4, now),
            0x14 => self.write_dhr(1, v, now),
            0x18 => self.write_dhr(1, v >> 4, now),
            0x1c => self.write_dhr(1, (v & 0xff) << 4, now),
            0x20 => {
                self.write_dhr(0, v, now);
                self.write_dhr(1, v >> 16, now);
            }
            0x24 => {
                self.write_dhr(0, v >> 4, now);
                self.write_dhr(1, v >> 20, now);
            }
            0x28 => {
                self.write_dhr(0, (v & 0xff) << 4, now);
                self.write_dhr(1, ((v >> 8) & 0xff) << 4, now);
            }
            0x34 => self.sr &= !(v & ((1 << 13) | (1 << 29))),
            _ if self.v1 => {}
            0x38 => self.ccr = v & 0x001f_001f,
            0x3c => {
                self.mcr = v;
            }
            _ => {
                self.regs.insert(off, v);
            }
        }
        Ok(Effects::default())
    }
    fn access_limitation(&self, o: u32, v: Option<u32>, a: Access) -> Option<AccessLimitation> {
        let v = super::access::payload(v?, o, a.width);
        if !self.clock {
            return Some(AccessLimitation::ClockDisabledWrite);
        }
        let bits = match o & !3 {
            0 if self.v1 => (0..2).fold(v & 0x1000_1000, |bits, ch| {
                let shift = Self::sh(ch);
                let cr = v >> shift;
                if cr & 4 != 0 && (cr >> 3) & 7 != 7 {
                    bits | (v & (0x3c << shift))
                } else {
                    bits
                }
            }),
            0 if self.external != 0 => (0..2).fold(0, |bits, ch| {
                let s = ch * 16;
                let sel = (v >> (s + 2)) & 15;
                if v & (2 << s) != 0 && sel != 0 && self.external & (1 << sel) == 0 {
                    bits | (v & (0x3e << s))
                } else {
                    bits
                }
            }),
            0 => {
                v & 0x10001000
                    | (0..2).fold(0, |m, ch| {
                        m | if v & (2 << (ch * 16)) != 0 && ((v >> (ch * 16 + 2)) & 15) != 0 {
                            v & (0x3e << (ch * 16))
                        } else {
                            0
                        }
                    })
            }
            0x3c if !self.v1 => {
                v & 0x03000300
                    | (0..2).fold(0, |m, ch| {
                        m | if (v >> (ch * 16)) & 7 >= 4 {
                            v & (7 << (ch * 16))
                        } else {
                            0
                        }
                    })
            }
            _ => 0,
        };
        (bits != 0).then_some(AccessLimitation::BitsNotModeled { bits })
    }
}
impl Timed for Dac {
    fn next_deadline(&self) -> Option<u64> {
        if self.paused.is_some() {
            return None;
        }
        self.pending.iter().flatten().copied().min()
    }
    fn on_deadline(&mut self) -> Effects {
        if let Some(t) = self.next_deadline() {
            self.settle(t);
        }
        Effects::default()
    }
}
impl IrqSource for Dac {
    fn irq_level(&self) -> bool {
        self.cr & self.sr & 0x20002000 != 0
    }
}
impl Resettable for Dac {
    fn reset(&mut self, _: u64) {
        self.cr = 0;
        self.dhr = [0; 2];
        self.dor = [0; 2];
        self.sr = 0;
        self.ccr = self.otrim[0] | (self.otrim[1] << 16);
        self.mcr = 0;
        self.regs.clear();
        if !self.v1 {
            for o in [0x48, 0x4c] {
                self.regs.insert(o, 0x10001);
            }
        }
        self.lfsr = [0xaaa; 2];
        self.tri = [(0, false); 2];
        self.ready = [false; 2];
        self.request = [false; 2];
        self.latched = [None; 2];
        self.paused = None;
        self.pending = [None; 2];
    }
}
