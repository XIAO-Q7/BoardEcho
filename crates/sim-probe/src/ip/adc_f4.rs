//! STM32F4 ADCv2 (RM0090). Deadlines are in HCLK cycles. The chip wiring
//! copies common register values between instances; no shared mutable state.
use super::{
    access,
    adc::{AdcParams, AnalogValue},
};
use crate::component::*;

const AWD: u32 = 1;
const EOC: u32 = 2;
const JEOC: u32 = 4;
const JSTRT: u32 = 8;
const STRT: u32 = 16;
const OVR: u32 = 32;

#[derive(Clone, Copy, Debug)]
struct Conversion {
    injected: bool,
    rank: u32,
    channel: u32,
    due: u64,
}

#[derive(Clone, Debug)]
pub struct AdcF4 {
    index: u8,
    params: AdcParams,
    inputs: [AnalogValue; 16],
    pub(crate) invalid_inputs: u32,
    sr: u32,
    cr1: u32,
    cr2: u32,
    smpr: [u32; 2], // indexed by channel / 10
    jofr: [u32; 4],
    htr: u32,
    ltr: u32,
    sqr: [u32; 3], // indexed by rank / 6
    jsqr: u32,
    jdr: [u32; 4],
    dr: u32,
    pub(crate) ccr: u32,
    active: Option<Conversion>,
    regular_rank: u32,
    injected_rank: u32,
    resume_regular: bool,
    dma_pending: bool,
    dma_stopped: bool,
    clock: bool,
    paused_at: u64,
    pclk_div: u64,
}

impl AdcF4 {
    pub fn new(index: u8) -> Self {
        Self {
            index,
            params: AdcParams {
                vrefint: 1.21,
                vsense: 0.76,
                ..Default::default()
            },
            inputs: [AnalogValue::Disconnected; 16],
            invalid_inputs: 0,
            sr: 0,
            cr1: 0,
            cr2: 0,
            smpr: [0; 2],
            jofr: [0; 4],
            htr: 0xfff,
            ltr: 0,
            sqr: [0; 3],
            jsqr: 0,
            jdr: [0; 4],
            dr: 0,
            ccr: 0,
            active: None,
            regular_rank: 0,
            injected_rank: 0,
            resume_regular: false,
            dma_pending: false,
            dma_stopped: false,
            clock: true,
            paused_at: 0,
            pclk_div: 1,
        }
    }
    pub(crate) fn state(&self) -> (u32, u32) {
        (self.sr, self.dr)
    }
    pub(crate) fn reference_voltage(&self) -> f64 {
        self.params.vdda
    }
    pub(crate) fn set_input(&mut self, ch: usize, value: AnalogValue) {
        if let Some(input) = self.inputs.get_mut(ch) {
            *input = value;
        }
    }
    pub(crate) fn set_clock(&mut self, on: bool, div: u64, now: u64) {
        if self.clock && !on {
            self.paused_at = now;
        }
        if !self.clock && on {
            if let Some(c) = &mut self.active {
                c.due = c.due.saturating_add(now - self.paused_at);
            }
        }
        self.clock = on;
        self.pclk_div = div.max(1);
    }
    pub(crate) fn dma_request(&self) -> bool {
        self.clock && self.dma_pending
    }
    fn bits(&self) -> u32 {
        12 - 2 * ((self.cr1 >> 24) & 3)
    }
    fn regular_len(&self) -> u32 {
        if self.cr1 & (1 << 8) != 0 {
            1 + (self.sqr[2] >> 20)
        } else {
            1
        }
    }
    fn schedule(&mut self, injected: bool, now: u64) {
        let rank = if injected {
            self.injected_rank
        } else {
            self.regular_rank
        };
        let channel = if injected {
            (self.jsqr >> (5 * (3 - (self.jsqr >> 20) + rank).min(3))) & 31
        } else {
            (self.sqr[(rank / 6) as usize] >> (5 * (rank % 6))) & 31
        };
        let sample = self.smpr.get((channel / 10) as usize).copied().unwrap_or(0);
        let cycles =
            [3, 15, 28, 56, 84, 112, 144, 480][((sample >> (3 * (channel % 10))) & 7) as usize];
        let prescaler = 2 + 2 * ((self.ccr >> 16) & 3);
        let duration = self.pclk_div * u64::from(prescaler * (cycles + self.bits()));
        self.active = now.checked_add(duration).map(|due| Conversion {
            injected,
            rank,
            channel,
            due,
        });
        self.sr |= if injected { JSTRT } else { STRT };
    }
    fn start(&mut self, injected: bool, now: u64) {
        if self.cr2 & 1 == 0 {
            return;
        }
        if let Some(c) = self.active {
            if c.injected || !injected {
                return;
            }
            // Injected conversions have priority; resample the interrupted rank.
            self.resume_regular = true;
        }
        self.schedule(injected, now);
    }
    fn sample(&mut self, ch: u32) -> u32 {
        let tsvref = self.index == 0 && self.ccr & (1 << 23) != 0;
        let volts = match ch {
            0..=15 => match self.inputs[ch as usize] {
                AnalogValue::Volts(v) => v,
                _ => {
                    self.invalid_inputs |= 1 << ch;
                    0.0
                }
            },
            18 if self.index == 0 && self.ccr & (1 << 22) != 0 => self.params.vbat / 4.0,
            16 | 18 if tsvref => self.params.vsense,
            17 if tsvref => self.params.vrefint,
            _ => 0.0,
        };
        ((volts / self.params.vdda).clamp(0.0, 1.0) * f64::from((1 << self.bits()) - 1)).round()
            as u32
    }
    fn complete(&mut self, c: Conversion) {
        let raw = self.sample(c.channel);
        let watchdog = 1 << if c.injected { 22 } else { 23 };
        if self.cr1 & watchdog != 0
            && (self.cr1 & (1 << 9) == 0 || self.cr1 & 31 == c.channel)
            && (raw < self.ltr || raw > self.htr)
        {
            self.sr |= AWD;
        }
        let shift = if self.cr2 & (1 << 11) == 0 {
            0
        } else if !c.injected && self.bits() == 6 {
            2
        } else {
            16 - self.bits()
        };
        if c.injected {
            // Subtract before alignment; JDR exposes the signed result in 16 bits.
            self.jdr[c.rank as usize] =
                (raw.wrapping_sub(self.jofr[c.rank as usize]) << shift) & 0xffff;
            if c.rank < self.jsqr >> 20 {
                self.injected_rank += 1;
                if self.cr1 & (1 << 12) == 0 {
                    self.schedule(true, c.due);
                }
            } else {
                self.injected_rank = 0;
                self.sr |= JEOC;
                if std::mem::take(&mut self.resume_regular) {
                    self.schedule(false, c.due);
                }
            }
            return;
        }

        let last = c.rank + 1 >= self.regular_len();
        let eoc = last || self.cr2 & (1 << 10) != 0;
        if eoc && self.sr & EOC != 0 {
            self.sr |= OVR;
        } else {
            self.dr = raw << shift;
            if eoc {
                self.sr |= EOC;
            }
            if self.cr2 & (1 << 8) != 0 && !self.dma_stopped {
                self.dma_pending = true;
                self.dma_stopped = last && self.cr2 & (1 << 9) == 0;
            }
        }
        if last {
            self.regular_rank = 0;
            let repeat = self.cr2 & 2 != 0 && self.sr & OVR == 0;
            if self.cr1 & (1 << 10) != 0 {
                self.resume_regular = repeat;
                self.schedule(true, c.due);
            } else if repeat {
                self.schedule(false, c.due);
            }
        } else {
            self.regular_rank += 1;
            let group = 1 + ((self.cr1 >> 13) & 7);
            if self.cr1 & (1 << 11) == 0 || !self.regular_rank.is_multiple_of(group) {
                self.schedule(false, c.due);
            }
        }
    }
    fn reg(&self, off: u32) -> u32 {
        match off {
            0 => self.sr,
            4 => self.cr1,
            8 => self.cr2,
            12 => self.smpr[1],
            16 => self.smpr[0],
            0x14..=0x20 => self.jofr[((off - 0x14) / 4) as usize],
            0x24 => self.htr,
            0x28 => self.ltr,
            0x2c..=0x34 => self.sqr[((0x34 - off) / 4) as usize],
            0x38 => self.jsqr,
            0x3c..=0x48 => self.jdr[((off - 0x3c) / 4) as usize],
            0x4c => self.dr,
            _ => 0,
        }
    }
}
impl MmioDevice for AdcF4 {
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        access::check(o, a, 0x100)?;
        Ok(access::extract(self.reg(o & !3), o, a.width))
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        let v = self.peek(o, a)?;
        if self.clock && o & !3 == 0x4c {
            self.sr &= !EOC;
            self.dma_pending = false;
        }
        Ok(v)
    }
    fn write(&mut self, o: u32, value: u32, a: Access) -> Result<Effects, AccessError> {
        access::check(o, a, 0x100)?;
        if !self.clock {
            return Ok(Effects::default());
        }
        let off = o & !3;
        let lane = access::payload(!0, o, a.width);
        let payload = access::payload(value, o, a.width);
        let v = (self.reg(off) & !lane) | payload;
        match off {
            0 => self.sr &= payload | !lane,
            4 => self.cr1 = v & 0x07c0_ffff,
            8 => {
                self.cr2 = v & 0x3f3f_0f83;
                if v & 1 == 0 {
                    self.active = None;
                    self.regular_rank = 0;
                    self.injected_rank = 0;
                    self.resume_regular = false;
                }
                if v & 0x101 != 0x101 {
                    self.dma_stopped = false;
                    self.dma_pending = false;
                }
                if payload & (1 << 30) != 0 {
                    self.start(false, a.position);
                }
                if payload & (1 << 22) != 0 {
                    self.start(true, a.position);
                }
            }
            12 => self.smpr[1] = v & 0x07ff_ffff,
            16 => self.smpr[0] = v & 0x3fff_ffff,
            0x14..=0x20 => self.jofr[((off - 0x14) / 4) as usize] = v & 0xfff,
            0x24 => self.htr = v & 0xfff,
            0x28 => self.ltr = v & 0xfff,
            0x2c => self.sqr[2] = v & 0xff_ffff,
            0x30 => self.sqr[1] = v & 0x3fff_ffff,
            0x34 => self.sqr[0] = v & 0x3fff_ffff,
            0x38 => self.jsqr = v & 0x3f_ffff,
            _ => {}
        }
        Ok(Effects::default())
    }
    fn access_limitation(&self, o: u32, value: Option<u32>, a: Access) -> Option<AccessLimitation> {
        let written = access::payload(value?, o, a.width);
        if !self.clock {
            return Some(AccessLimitation::ClockDisabledWrite);
        }
        let bits = if o & !3 == 8 {
            written & ((3 << 28) | (3 << 20))
        } else {
            0
        };
        (bits != 0).then_some(AccessLimitation::BitsNotModeled { bits })
    }
}
impl Timed for AdcF4 {
    fn next_deadline(&self) -> Option<u64> {
        self.active.filter(|_| self.clock).map(|c| c.due)
    }
    fn on_deadline(&mut self) -> Effects {
        if let Some(c) = self.active.take() {
            self.complete(c);
        }
        Effects::default()
    }
}
impl Resettable for AdcF4 {
    fn reset(&mut self, _: u64) {
        *self = Self {
            inputs: self.inputs,
            clock: self.clock,
            pclk_div: self.pclk_div,
            ccr: self.ccr,
            ..Self::new(self.index)
        };
    }
}
impl IrqSource for AdcF4 {
    fn irq_level(&self) -> bool {
        [(AWD, 6), (EOC, 5), (JEOC, 7), (OVR, 26)]
            .iter()
            .any(|&(flag, ie)| self.sr & flag != 0 && self.cr1 & (1 << ie) != 0)
    }
}

#[derive(Default, Clone, Debug)]
pub struct AdcF4Common {
    pub(crate) clock_disabled: bool,
    pub(crate) ccr: u32,
    pub(crate) data: [(u32, u32); 3],
}
impl MmioDevice for AdcF4Common {
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        access::check(o, a, 0x100)?;
        if self.clock_disabled {
            return Ok(0);
        }
        let v = match o & !3 {
            0 => self
                .data
                .iter()
                .enumerate()
                .fold(0, |v, (i, (sr, _))| v | ((sr & 63) << (8 * i))),
            4 => self.ccr,
            8 => self.data[0].1 | (self.data[1].1 << 16),
            _ => 0,
        };
        Ok(access::extract(v, o, a.width))
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        self.peek(o, a)
    }
    fn write(&mut self, o: u32, v: u32, a: Access) -> Result<Effects, AccessError> {
        access::check(o, a, 0x100)?;
        if !self.clock_disabled && o & !3 == 4 {
            self.ccr = ((self.ccr & !access::payload(!0, o, a.width))
                | access::payload(v, o, a.width))
                & 0x00c3_ef1f;
        }
        Ok(Effects::default())
    }
    fn access_limitation(&self, o: u32, value: Option<u32>, a: Access) -> Option<AccessLimitation> {
        let written = access::payload(value?, o, a.width);
        if self.clock_disabled {
            return Some(AccessLimitation::ClockDisabledWrite);
        }
        // CSR/CDR are live even in independent mode; CCR.MULTI and multimode DMA are storage only.
        let bits = if o & !3 == 4 {
            written & 0x0000_e01f
        } else {
            0
        };
        (bits != 0).then_some(AccessLimitation::BitsNotModeled { bits })
    }
}
impl Resettable for AdcF4Common {
    fn reset(&mut self, _: u64) {
        self.ccr = 0;
    }
}

#[cfg(test)]
#[path = "adc_f4_tests.rs"]
mod tests;
