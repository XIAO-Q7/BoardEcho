//! Wide and paired SAR ADCs. Algorithms adapted from project-owned legacy ip/adc.rs.
//! One sampling/completion event per deadline; pure peek never advances hardware.
use crate::component::*;
mod sar;
pub use sar::{Common, Sar};
use std::collections::{BTreeMap, VecDeque};
#[cfg(test)]
#[path = "adc_tests.rs"]
mod tests;
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AnalogValue {
    Volts(f64),
    Floating,
    Disconnected,
    Conflict,
}
#[derive(Clone, Copy, Debug)]
pub struct AdcParams {
    pub sar: Sar,
    pub vdda: f64,
    pub vrefint: f64,
    pub vbat: f64,
    pub vsense: f64,
}
impl Default for AdcParams {
    fn default() -> Self {
        Self {
            sar: Sar::Wide,
            vdda: 3.3,
            vrefint: 6560.0 / 16383.0 * 3.0,
            vbat: 3.3,
            vsense: 4084.0 / 16383.0 * 3.0,
        }
    }
}
#[derive(Clone, Debug)]
pub struct Adc {
    params: AdcParams,
    regs: BTreeMap<u32, u32>,
    fifo: VecDeque<u32>,
    conv: Option<(u64, u64, bool, usize)>,
    sampled: bool,
    hold: f64,
    paused: Option<(u64, f64)>,
    cal_at: Option<u64>,
    ready_at: Option<u64>,
    ovs: (u64, u32),
    inputs: [AnalogValue; 20],
    pub(crate) invalid_inputs: u32,
    clock: bool,
    kernel: f64,
    bus_ratio: f64,
    supply: bool,
    pub(crate) supply_warning: bool,
    trigger_mask: [u32; 2],
}
impl Adc {
    pub fn new(params: AdcParams) -> Self {
        assert!(params.vdda.is_finite() && params.vdda > 0.0);
        let mut a = Self {
            params,
            regs: BTreeMap::new(),
            fifo: VecDeque::new(),
            conv: None,
            sampled: false,
            hold: 0.,
            paused: None,
            cal_at: None,
            ready_at: None,
            ovs: (0, 0),
            inputs: [AnalogValue::Disconnected; 20],
            invalid_inputs: 0,
            clock: true,
            kernel: 1.0,
            bus_ratio: 1.0,
            supply: true,
            supply_warning: false,
            trigger_mask: [0; 2],
        };
        a.reset(0);
        a
    }
    fn r(&self, o: u32) -> u32 {
        *self.regs.get(&o).unwrap_or(&0)
    }
    fn set(&mut self, o: u32, v: u32) {
        self.regs.insert(o, v);
    }
    fn flag(&mut self, v: u32) {
        self.set(0, self.r(0) | v);
    }
    pub(crate) fn reference_voltage(&self) -> f64 {
        self.params.vdda
    }
    pub fn set_input(&mut self, ch: usize, v: AnalogValue) {
        if ch < 20 {
            self.inputs[ch] = v;
        }
    }
    pub fn set_supply(&mut self, on: bool) {
        if !on {
            self.set(0, self.r(0) & !4096);
        } else if !self.supply && self.r(8) & (3 << 28) == 1 << 28 {
            self.flag(4096);
        }
        self.supply = on;
    }
    pub fn set_clock(&mut self, on: bool, ratio: f64) {
        assert!(ratio.is_finite() && ratio >= 0.0);
        self.clock = on;
        self.kernel = ratio;
    }
    pub(crate) fn clock_at(&mut self, on: bool, bus: f64, kernel: f64, now: u64) {
        let old = self.ratio();
        self.set_clock_domain(on, bus, kernel);
        if !self.paired() {
            return;
        }
        let new = self.ratio();
        if !on || new == 0. {
            if old > 0. && self.paused.is_none() {
                self.paused = Some((now, old));
            }
            return;
        }
        let (origin, rate) = self.paused.take().unwrap_or((now, old));
        if rate == 0. || (origin == now && rate == new) {
            return;
        }
        // Scale only unconsumed ADC cycles. Time spent gated is never work.
        let resume = |t: u64| {
            now.saturating_add((t.saturating_sub(origin) as f64 * new / rate).ceil() as u64)
        };
        self.cal_at = self.cal_at.map(resume);
        self.ready_at = self.ready_at.map(resume);
        if let Some((s, c, _, _)) = &mut self.conv {
            *s = resume(*s);
            *c = resume(*c);
        }
    }
    pub fn set_clock_domain(&mut self, on: bool, bus: f64, kernel: f64) {
        assert!(bus.is_finite() && bus >= 1.0);
        self.bus_ratio = bus;
        self.set_clock(on, kernel);
    }
    pub(crate) fn connect_trigger(&mut self, port: u8) {
        self.trigger_mask[(port / 32) as usize] |= 1 << (port % 32);
    }
    fn external(&self, inj: bool) -> bool {
        if inj {
            self.r(0x4c) & (3 << 7) != 0
        } else {
            self.r(0xc) & (3 << 10) != 0
        }
    }
    fn len(&self, inj: bool) -> usize {
        if inj {
            (self.r(0x4c) & 3) as usize + 1
        } else {
            (self.r(0x30) & 15) as usize + 1
        }
    }
    fn channel(&self, inj: bool, i: usize) -> usize {
        if inj {
            ((self.r(0x4c) >> (9 + 6 * i)) & 31) as usize
        } else {
            let (r, p) = if i < 4 {
                (0, 6 + 6 * i)
            } else {
                ((i + 1) / 5, 6 * ((i + 1) % 5))
            };
            ((self.r(0x30 + 4 * r as u32) >> p) & 31) as usize
        }
    }
    fn cycles(&self, n: u64) -> u64 {
        let value = n as f64 * self.ratio();
        if self.paired() {
            value.ceil().max(1.) as u64
        } else {
            value.round().max(1.) as u64
        }
    }
    fn start(&mut self, now: u64, inj: bool, i: usize) {
        let ch = self.channel(inj, i).min(19);
        let smp = ((self.r(0x14 + 4 * (ch / 10) as u32) >> (3 * (ch % 10))) & 7) as usize;
        let (sample, total) = if self.paired() {
            self.timings(smp)
        } else {
            let a = self.cycles([5, 6, 12, 20, 36, 68, 391, 814][smp]);
            (
                a,
                a.saturating_add(self.cycles([17, 15, 13, 11][((self.r(0xc) >> 2) & 3) as usize])),
            )
        };
        self.conv = now
            .checked_add(sample)
            .zip(now.checked_add(total))
            .map(|(s, c)| (s, c, inj, i));
        self.sampled = false;
    }
    fn volts(&mut self, ch: usize) -> f64 {
        match ch {
            0 => {
                if self.r(0x308) & (1 << 22) != 0 {
                    self.params.vrefint
                } else {
                    0.0
                }
            }
            18 => {
                if self.r(0x308) & (1 << 24) != 0 {
                    self.params.vbat / 4.0
                } else {
                    0.0
                }
            }
            19 => {
                if self.r(0x308) & (1 << 23) != 0 {
                    self.params.vsense
                } else {
                    0.0
                }
            }
            _ => match self.inputs.get(ch) {
                Some(AnalogValue::Volts(v)) if v.is_finite() => *v,
                _ => {
                    self.invalid_inputs |= 1 << ch;
                    0.0
                }
            },
        }
    }
    fn result(&self, ch: usize, sum: u64, n: u32) -> u32 {
        let bits = [14, 12, 10, 8][((self.r(0xc) >> 2) & 3) as usize];
        let ovs = self.r(0x10) & 1 != 0;
        let sh = (self.r(0x10) >> 5) & 15;
        let v = if ovs {
            if sh == 0 {
                sum
            } else {
                (sum + (1 << (sh - 1))) >> sh
            }
        } else {
            sum / u64::from(n.max(1))
        } as i64;
        let bits = if ovs { bits + 10 } else { bits };
        let mut value = v;
        for i in 0..4 {
            let o = self.r(0x60 + 4 * i);
            let off = i64::from(o & 0xffffff);
            if off == 0 || ((o >> 27) & 31) as usize != ch {
                continue;
            }
            let r = if o & (1 << 24) != 0 { v + off } else { v - off };
            value = if o & (1 << 25) != 0 {
                r.clamp(0, (1i64 << bits) - 1)
            } else if o & (1 << 26) != 0 {
                r.clamp(-(1i64 << (bits - 1)), (1i64 << (bits - 1)) - 1)
            } else {
                r
            };
            break;
        }
        (value as u32) << ((self.r(0x10) >> 28) & 15)
    }
    fn push(&mut self, value: u32) {
        let depth = if !self.paired() && self.r(0xc) & 3 != 0 {
            8
        } else {
            1
        };
        if self.r(0xc) & 4096 != 0 {
            if !self.fifo.is_empty() {
                self.flag(16);
            }
            self.fifo.clear();
            self.fifo.push_back(value);
        } else if self.fifo.len() >= depth {
            self.flag(16);
        } else if self.r(0) & 16 == 0 {
            self.fifo.push_back(value);
        }
        self.flag(4);
    }
    fn control(&mut self, v: u32, now: u64) {
        // ADVREGEN, ADEN, ADSTART and JADSTART all request use of VDDA.
        self.supply_warning |= !self.supply && v & ((1 << 28) | 0b1101) != 0;
        let old = self.r(8);
        let v = if self.paired() {
            let req = self.power(v, now);
            if req >> 31 != 0 || self.ready_at.is_some() || req & (3 << 28) != 1 << 28 {
                self.set(8, req);
                return;
            }
            req
        } else {
            v
        };
        let mask = (3 << 28) | (15 << 24) | (1 << 16);
        let mut cr = (old & !mask) | (v & mask);
        if !self.paired() && cr & (3 << 28) == 1 << 28 && self.supply {
            self.flag(4096);
        }
        if v & 1 != 0 && self.r(0) & 4096 != 0 && cr & 1 == 0 {
            cr |= 1;
            self.flag(1);
        }
        if v & 2 != 0 && cr & 1 != 0 && cr & 12 == 0 {
            cr &= !1;
            self.set(0, self.r(0) & !1);
            self.conv = None;
        }
        for inj in [false, true] {
            let bit = if inj { 8 } else { 4 };
            let stop = if inj { 32 } else { 16 };
            if v & stop != 0 && cr & bit != 0 {
                cr &= !bit;
                if self.conv.is_some_and(|c| c.2 == inj) {
                    self.conv = None;
                    self.ovs = (0, 0);
                }
            }
            if v & bit != 0 && v & stop == 0 && old & bit == 0 && cr & 1 != 0 {
                cr |= bit;
                if self.ratio() > 0.0 && !self.external(inj) && (inj || self.conv.is_none()) {
                    self.ovs = (0, 0);
                    self.start(now, inj, 0);
                }
            }
        }
        self.set(8, cr);
    }
    pub fn trigger(&mut self, port: u8, now: u64) {
        let inj = port >= 32;
        let sel = u32::from(port % 32);
        let configured = if inj {
            (self.r(0x4c) >> 2) & 31
        } else {
            (self.r(0xc) >> 5) & 31
        };
        if !self.clock
            || self.ratio() == 0.0
            || self.ready_at.is_some()
            || self.r(8) & 1 == 0
            || !self.external(inj)
            || configured != sel
            || self.r(8) & if inj { 8 } else { 4 } == 0
        {
            return;
        }
        self.supply_warning |= !self.supply;
        if self.conv.is_some_and(|c| !inj || c.2) {
            return;
        }
        self.ovs = (0, 0);
        self.start(now, inj, 0);
    }
    pub fn dma_request(&self) -> bool {
        self.clock && self.r(0xc) & 1 != 0 && !self.fifo.is_empty()
    }
    pub fn dma_done(&mut self) {
        if self.r(0xc) & 3 == 1 {
            self.set(8, self.r(8) & !4);
            if self.conv.is_some_and(|c| !c.2) {
                self.conv = None;
                self.ovs = (0, 0);
            }
        }
    }
    fn image(&self, o: u32) -> u32 {
        match o {
            8 if self.paired() => self.r(8) & !0x32,
            8 => self.r(8) & !0x80000032,
            0x40 => self.fifo.front().copied().unwrap_or_else(|| self.r(0x40)),
            0x300 => self.r(0) & 0x7ff,
            _ => self.r(o),
        }
    }
}
impl Timed for Adc {
    fn next_deadline(&self) -> Option<u64> {
        if self.paired() && (!self.clock || self.ratio() == 0.) {
            return None;
        }
        self.cal_at
            .or(self.ready_at)
            .or_else(|| self.conv.map(|c| if self.sampled { c.1 } else { c.0 }))
    }
    fn on_deadline(&mut self) -> Effects {
        if self.cal_at.take().is_some() {
            self.set(8, self.r(8) & !(1 << 31));
            return Effects::default();
        }
        if self.ready_at.take().is_some() {
            self.flag(1);
            return Effects::default();
        }
        let Some((_, tc, inj, i)) = self.conv else {
            return Effects::default();
        };
        if !self.sampled {
            self.sampled = true;
            if self.paired() {
                self.hold = self.input12(self.channel(inj, i));
            }
            if !inj {
                self.flag(2);
            }
            return Effects::default();
        }
        let ch = self.channel(inj, i);
        let voltage = if self.paired() {
            self.hold
        } else {
            self.volts(ch)
        };
        let bits = self.resolution();
        let fraction = (voltage / self.params.vdda).clamp(0., 1.);
        let raw = if self.paired() {
            (fraction * f64::from((1 << bits) - 1)).round() as u64
        } else {
            (fraction * 16383.).round() as u64 >> (14 - bits)
        };
        self.ovs.0 += raw;
        self.ovs.1 += 1;
        let n = if self.r(0x10) & if inj { 2 } else { 1 } != 0 {
            if self.paired() {
                2 << ((self.r(16) >> 2) & 7)
            } else {
                ((self.r(0x10) >> 16) & 1023) + 1
            }
        } else {
            1
        };
        if self.ovs.1 < n {
            self.start(tc, inj, i);
            return Effects::default();
        }
        let value = if self.paired() {
            self.result12(ch, inj)
        } else {
            self.result(ch, self.ovs.0, self.ovs.1)
        };
        self.ovs = (0, 0);
        if inj {
            self.set(0x80 + 4 * i as u32, value);
            self.flag(32);
        } else {
            self.push(value);
            if self.paired() {
                self.set(0x40, self.fifo.front().copied().unwrap_or(value));
            }
        }
        if i + 1 < self.len(inj) {
            self.start(tc, inj, i + 1);
        } else {
            self.flag(if inj { 64 } else { 8 });
            if !self.external(inj) {
                self.set(8, self.r(8) & !if inj { 8 } else { 4 });
            }
            self.conv = None;
            if inj && self.r(8) & 4 != 0 && !self.external(false) || !inj && self.r(0xc) & 8192 != 0
            {
                self.start(tc, false, 0);
                if !inj {
                    self.set(8, self.r(8) | 4);
                }
            }
        }
        Effects::default()
    }
}
impl MmioDevice for Adc {
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        super::access::check(o, a, 0x400)?;
        let r = o & !3;
        let v = self.image(r);
        if r == 0x40 {
            self.fifo.pop_front();
            if self.fifo.is_empty() {
                self.set(0, self.r(0) & !4);
            }
        } else if (0x80..=0x8c).contains(&r) {
            self.set(0, self.r(0) & !32);
        }
        Ok(super::access::extract(v, o, a.width))
    }
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        super::access::check(o, a, 0x400)?;
        Ok(super::access::extract(self.image(o & !3), o, a.width))
    }
    fn write(&mut self, o: u32, v: u32, a: Access) -> Result<Effects, AccessError> {
        super::access::check(o, a, 0x400)?;
        if !self.clock {
            return Ok(Effects::default());
        }
        let v = super::access::payload(v, o, a.width);
        let o = o & !3;
        match o {
            0 => self.set(0, self.r(0) & !(v & 0x3ff)),
            4 => self.set(4, v & 0x3ff),
            8 => self.control(v, a.position),
            0x14 if self.paired() => self.set(o, v & 0xbfffffff),
            0x14 | 0x18 => self.set(o, v & 0x3fffffff),
            0x40 | 0x80..=0x8c if self.paired() => {}
            0x20 if self.paired() => self.set(o, v & 0x0fff0fff),
            0x24 | 0x28 if self.paired() => self.set(o, v & 0xff00ff),
            0x1c => self.set(o, v & 0xfffff),
            _ => self.set(o, v),
        }
        Ok(Effects::default())
    }
    fn access_limitation(&self, o: u32, v: Option<u32>, a: Access) -> Option<AccessLimitation> {
        let v = super::access::payload(v?, o, a.width);
        if !self.clock {
            return Some(AccessLimitation::ClockDisabledWrite);
        }
        let o = o & !3;
        let bits = match o {
            8 if !self.supply => v & (1 << 28),
            0xc if self.paired() => {
                v & 0x023f4000
                    | if (v >> 10) & 3 >= 2 { v & 0xc00 } else { 0 }
                    | if self.external(false) && self.trigger_mask[0] & (1 << ((v >> 5) & 31)) == 0
                    {
                        v & 0xfe0
                    } else {
                        0
                    }
            }
            0xc => {
                v & 0x01d14000
                    | if v & 3 == 2 { 2 } else { 0 }
                    | if (v >> 10) & 3 >= 2 { v & (3 << 10) } else { 0 }
                    | if self.external(false) && self.trigger_mask[0] & (1 << ((v >> 5) & 31)) == 0
                    {
                        v & 0x7e0
                    } else {
                        0
                    }
            }
            0x10 => v & 0x0800e200,
            0x4c => {
                if (v >> 7) & 3 >= 2 {
                    v & 0x180
                } else {
                    0
                }
            }
            0x70 => v & 0x80000000,
            0xa0 | 0xa4 if self.paired() => 0,
            0xa0 | 0xa4 | 0xc0 => v,
            _ => 0,
        };
        (bits != 0).then_some(AccessLimitation::BitsNotModeled { bits })
    }
}
impl IrqSource for Adc {
    fn irq_level(&self) -> bool {
        self.r(0) & self.r(4) & 0x3ff != 0
    }
}
impl Resettable for Adc {
    fn reset(&mut self, _: u64) {
        self.supply_warning = false;
        self.regs.clear();
        self.set(8, 1 << 29);
        self.set(0xc, 0x80000000);
        self.paused = None;
        self.cal_at = None;
        self.ready_at = None;
        if self.paired() {
            self.set(0x20, 0xfff0000);
            self.set(0x24, 0xff0000);
            self.set(0x28, 0xff0000);
        } else {
            for o in [0xac, 0xb4, 0xbc] {
                self.set(o, 0x1ffffff);
            }
        }
        self.fifo.clear();
        self.conv = None;
        self.ovs = (0, 0);
        self.sampled = false;
        self.invalid_inputs = 0;
    }
}
