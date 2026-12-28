//! A bounded STM32-style timer subset: up/down/center, repetition, preload, update/IRQ and
//! ITR0 reset/trigger/external-clock modes. No chip names, IRQ numbers or peer references.
//! Adapted algorithms: XIAO-Q7, BoardEcho 090e8f78, spike/probe/src/ip/tim.rs.
//! See docs/design/source-reuse.md for provenance and intentionally unsupported features.
use crate::component::*;
use std::collections::BTreeMap;
type TiClock = (u64, u64, Option<(u32, u8)>);
#[cfg(test)]
#[path = "timer_tests.rs"]
mod tests;

pub const CR1: u32 = 0x00;
pub const CR2: u32 = 0x04;
pub const SMCR: u32 = 0x08;
pub const DIER: u32 = 0x0c;
pub const SR: u32 = 0x10;
pub const EGR: u32 = 0x14;
pub const CCMR1: u32 = 0x18;
pub const CCMR2: u32 = 0x1c;
pub const CCER: u32 = 0x20;
pub const CCR1: u32 = 0x34;
pub const CCR4: u32 = 0x40;
pub const CNT: u32 = 0x24;
pub const PSC: u32 = 0x28;
pub const ARR: u32 = 0x2c;
pub const RCR: u32 = 0x30;
const CEN: u32 = 1;
const UDIS: u32 = 2;
const URS: u32 = 4;
const OPM: u32 = 8;
const DIR: u32 = 16;
const CMS: u32 = 96;
const ARPE: u32 = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimerParams {
    pub bits: u8,
    /// Fixed logical positions per timer clock, always nonzero.
    pub clock_divider: u32,
    pub updown: bool,
    /// Zero for no repetition counter, otherwise 1..=16 implemented bits.
    pub rep_bits: u8,
    pub channels: u8,
    /// Some(complementary channel mask) enables the advanced output stage.
    pub advanced: Option<u8>,
    pub v2: bool,
}

#[derive(Clone, Debug)]
pub struct Timer {
    params: TimerParams,
    cr1: u32,
    cr2: u32,
    smcr: u32,
    dier: u32,
    sr: u32,
    psc: u32,
    active_psc: u32,
    arr: u32,
    active_arr: u32,
    /// Position inside the counter cycle, not necessarily the firmware-visible CNT.
    count: u64,
    /// Most recent complete prescaled tick; writes preserve the fractional phase.
    anchor: u64,
    edge_prescaler: u32,
    rcr: u32,
    repetition: u32,
    ccmr: [u32; 2],
    ccer: u32,
    ccr: [u32; 4],
    ccr_pre: [u32; 4],
    oc_ref: [bool; 4],
    inputs: [Option<bool>; 4],
    ic_count: [u8; 4],
    bdtr: u32,
    moe_off_at: Option<u64>,
    settled: u64,
    stored: BTreeMap<u32, u32>,
    clock_on: bool,
    pub(crate) ug_ticks: u8,
    // A software update transfers the preload now, but UIF crosses back later.
    // Multiple writes can be in flight; SR clears only already-visible flags.
    ug: std::collections::VecDeque<u64>,
    dreq: u32,
    pulses: Vec<u8>,
    last_ref: [bool; 4],
    ti_sources: [TiClock; 16],
    tisel: u8,
    ti_next: Option<u128>,
    ti_level: bool,
    itr_mask: u16,
}

impl Timer {
    pub fn new(params: TimerParams) -> Self {
        assert!(
            matches!(params.bits, 16 | 32)
                && params.clock_divider > 0
                && params.channels <= 4
                && params.rep_bits <= 16
        );
        let mut t = Self {
            params,
            cr1: 0,
            cr2: 0,
            smcr: 0,
            dier: 0,
            sr: 0,
            psc: 0,
            active_psc: 0,
            arr: 0,
            active_arr: 0,
            count: 0,
            anchor: 0,
            edge_prescaler: 0,
            rcr: 0,
            repetition: 0,
            ccmr: [0; 2],
            ccer: 0,
            ccr: [0; 4],
            ccr_pre: [0; 4],
            oc_ref: [false; 4],
            inputs: [None; 4],
            ic_count: [0; 4],
            bdtr: 0,
            moe_off_at: None,
            settled: 0,
            stored: BTreeMap::new(),
            clock_on: true,
            ug_ticks: 0,
            ug: Default::default(),
            dreq: 0,
            pulses: Vec::new(),
            last_ref: [false; 4],
            ti_sources: [(0, 1, None); 16],
            tisel: 0,
            ti_next: None,
            ti_level: false,
            itr_mask: 0,
        };
        t.reset(0);
        t
    }

    fn max(&self) -> u32 {
        if self.params.bits == 32 {
            u32::MAX
        } else {
            0xffff
        }
    }
    fn tick(&self) -> u64 {
        (u64::from(self.active_psc) + 1) * u64::from(self.params.clock_divider)
    }
    fn center(&self) -> bool {
        self.params.updown && self.cr1 & CMS != 0
    }
    fn down(&self) -> bool {
        self.params.updown && !self.center() && self.cr1 & DIR != 0
    }
    fn cycle(&self) -> u64 {
        if self.center() {
            2 * u64::from(self.active_arr)
        } else {
            u64::from(self.active_arr) + 1
        }
    }
    fn down_half(&self, p: u64) -> bool {
        self.center() && self.cycle() != 0 && p % self.cycle() >= u64::from(self.active_arr)
    }
    fn cnt_of(&self, p: u64) -> u64 {
        let arr = u64::from(self.active_arr);
        if self.center() {
            if arr == 0 {
                return 0;
            }
            let p = p % (2 * arr);
            if p <= arr {
                p
            } else {
                2 * arr - p
            }
        } else if self.down() {
            arr - p % (arr + 1)
        } else {
            p
        }
    }
    fn pos_of(&self, cnt: u64, down: bool) -> u64 {
        let arr = u64::from(self.active_arr);
        if self.center() {
            let c = cnt.min(arr);
            if down && c > 0 {
                2 * arr - c
            } else {
                c
            }
        } else if self.down() {
            arr.saturating_sub(cnt)
        } else {
            cnt
        }
    }
    fn boundary_ticks(&self, p: u64) -> u64 {
        if self.center() && p < u64::from(self.active_arr) {
            u64::from(self.active_arr) - p
        } else {
            self.cycle() - p
        }
    }
    fn counting(&self) -> bool {
        self.clock_on
            && self.cr1 & CEN != 0
            && self.active_arr != 0
            && !self.encoder()
            && self.sms() != 7
    }
    fn position(&self, now: u64) -> u64 {
        if self.counting() {
            ((u128::from(self.count % self.cycle())
                + u128::from(now - self.anchor) / u128::from(self.tick()))
                % u128::from(self.cycle())) as u64
        } else {
            self.count
        }
    }
    fn sync(&mut self, now: u64) {
        if self.counting() {
            self.count = self.position(now);
            self.anchor += ((now - self.anchor) / self.tick()) * self.tick();
        } else {
            self.anchor = now;
        }
    }
    fn update(&mut self, flag: bool) -> Effects {
        if self.cr1 & UDIS != 0 {
            return Effects::default();
        }
        self.active_psc = self.psc;
        self.active_arr = self.arr & self.max();
        self.repetition = self.rcr;
        for ch in 0..usize::from(self.params.channels) {
            if self.ccmr[ch / 2] & (8 << (8 * (ch % 2))) != 0 {
                self.ccr[ch] = self.ccr_pre[ch] & self.max();
            }
        }
        if flag {
            self.sr |= 1;
            self.dma_event(1);
            if self.cr2 & 8 != 0 {
                self.dma_event(0x1e);
            }
        }
        self.trigger_event(2);
        Effects::default()
    }
    pub(crate) fn posted_update(&self) -> Option<u64> {
        self.clock_on.then(|| self.ug.back().copied()).flatten()
    }
    fn generate_update(&mut self, now: u64) -> Effects {
        let old = self.cnt_of(self.count);
        self.count = 0;
        self.anchor = now;
        self.edge_prescaler = 0;
        self.trigger_event(0);
        let e = self.update(self.cr1 & URS == 0);
        // MMS=000 emits UG/reset, including when update generation is disabled.
        let new = self.cnt_of(self.count);
        for ch in 0..usize::from(self.params.channels) {
            if self.output_channel(ch) && old != new && u64::from(self.ccr[ch]) == new {
                self.sr |= 2 << ch;
                self.cc_dma(ch);
            }
        }
        self.trigger_refs(now);
        e
    }
    fn check_access(offset: u32, access: Access) -> Result<(), AccessError> {
        let bytes = match access.width {
            Width::Byte => 1,
            Width::Half => 2,
            Width::Word => 4,
        };
        if !offset.is_multiple_of(bytes) {
            return Err(AccessError::Unaligned);
        }
        if offset >= 0x400 {
            return Err(AccessError::UnknownRegister(offset));
        }
        Ok(())
    }
    fn image(&self, offset: u32, now: u64) -> Result<u32, AccessError> {
        Ok(match offset {
            CR1 if self.center() => {
                (self.cr1 & !DIR)
                    | if self.down_half(self.position(now)) {
                        DIR
                    } else {
                        0
                    }
            }
            CR1 => self.cr1,
            CR2 => self.cr2,
            SMCR => self.smcr,
            DIER => self.dier,
            SR => self.sr,
            EGR => 0,
            CNT => {
                let c = self.cnt_of(self.position(now)) as u32;
                if self.params.v2 && self.cr1 & (1 << 11) != 0 {
                    (c & 0x7fff_ffff) | ((self.sr & 1) << 31)
                } else {
                    c
                }
            }
            PSC => self.psc,
            ARR => self.arr,
            RCR if self.params.rep_bits > 0 => self.rcr,
            CCMR1 | CCMR2 => self.ccmr[((offset - CCMR1) / 4) as usize],
            CCER => self.ccer,
            0x44 => self.bdtr,
            0x5c if self.params.v2 => u32::from(self.tisel),
            CCR1..=CCR4 => self.ccr_pre[((offset - CCR1) / 4) as usize],
            _ => *self.stored.get(&offset).unwrap_or(&0),
        })
    }
}

impl MmioDevice for Timer {
    fn digital_effect_phase(&self) -> DigitalEffectPhase {
        DigitalEffectPhase::CpuRetirement
    }
    fn access_limitation(
        &self,
        offset: u32,
        value: Option<u32>,
        access: Access,
    ) -> Option<AccessLimitation> {
        if !self.clock_on && value.is_some() {
            return Some(AccessLimitation::ClockDisabledWrite);
        }
        let reg = offset & !3;
        let v = (value? & Self::width_mask(access.width)) << ((offset & 3) * 8);
        let v = if self.params.v2 {
            v
        } else {
            match reg {
                CR1 => v & 0x3ff,
                0x04..=0x20 | 0x44 => v & 0xffff,
                _ => v,
            }
        };
        if v == 0 {
            return None;
        }
        let bits = match reg {
            CR1 => {
                (if self.params.v2 { v & (1 << 12) } else { 0 })
                    | if !self.params.updown { v & 0x70 } else { 0 }
            }
            CR2 => {
                v & 0x80
                    | if matches!(self.mms(), 1 | 8..) {
                        v & 0x0200_0070
                    } else {
                        0
                    }
                    | if self.params.v2 && matches!(self.mms2(), 1 | 8 | 9 | 11..) {
                        v & 0x00f0_0000
                    } else {
                        0
                    }
            }
            SMCR => {
                v & 0xff80
                    | if self.sms() == 0
                        || self.encoder()
                        || (matches!(self.sms(), 4 | 6 | 7 | 8)
                            && self.selected_trigger_available())
                    {
                        0
                    } else {
                        v & 0x0031_0077
                    }
            }
            DIER => v & 0x20a0,
            0x44 => v & 0x0300_7000,
            CCMR1 | CCMR2 => {
                let pair = ((reg - CCMR1) / 4) as usize;
                (0..2)
                    .filter(|k| self.output_channel(pair * 2 + k))
                    .fold(0, |bits, k| {
                        bits | (v & (0x80 << (k * 8)))
                            | if self.oc_mode(pair * 2 + k) > 7 {
                                v & (0x10070 << (k * 8))
                            } else {
                                0
                            }
                    })
            }
            RCR if self.params.rep_bits == 0 => v,
            0x48 | 0x4c | 0x50 if !self.params.v2 => v,
            0x58 | 0x3dc | 0x3e0 if self.params.v2 => v,
            SR | EGR | CNT | PSC | ARR | RCR | CCER | CCR1..=CCR4 => 0,
            0x5c if self.params.v2 => 0,
            _ if self
                .ti_sources
                .iter()
                .any(|s| s.2.is_some_and(|(o, _)| o == reg)) =>
            {
                0
            }
            _ => return Some(AccessLimitation::RegisterStoredOnly),
        };
        (bits != 0).then_some(AccessLimitation::BitsNotModeled { bits })
    }
    fn read(&mut self, offset: u32, access: Access) -> Result<u32, AccessError> {
        Self::check_access(offset, access)?;
        let reg = offset & !3;
        let v = self.image(reg, access.position)?;
        if (CCR1..=CCR4).contains(&reg) {
            let ch = ((reg - CCR1) / 4) as usize;
            if self.ccs(ch) != 0 {
                self.sr &= !(2 << ch);
            }
        }
        Ok((v >> ((offset & 3) * 8)) & Self::width_mask(access.width))
    }
    fn peek(&self, offset: u32, access: Access) -> Result<u32, AccessError> {
        Self::check_access(offset, access)?;
        Ok(
            (self.image(offset & !3, access.position)? >> ((offset & 3) * 8))
                & Self::width_mask(access.width),
        )
    }
    fn write(&mut self, offset: u32, value: u32, access: Access) -> Result<Effects, AccessError> {
        Self::check_access(offset, access)?;
        if !self.clock_on {
            return Ok(Effects::default());
        }
        let value = (value & Self::width_mask(access.width)) << ((offset & 3) * 8);
        let offset = offset & !3;
        let value = if self.params.v2 {
            value
        } else {
            match offset {
                CR1 => value & 0x3ff,
                0x04..=0x20 | 0x44 => value & 0xffff,
                _ => value,
            }
        };
        let now = access.position;
        self.settled = now;
        self.sync(now);
        match offset {
            CR1 => {
                let starting = self.cr1 & CEN == 0;
                let cnt = self.cnt_of(self.count);
                let old_center = self.center();
                let down = self.down_half(self.count) || self.down();
                self.cr1 = if (old_center && value & CMS != 0) || self.encoder() {
                    (value & !DIR) | (self.cr1 & DIR)
                } else {
                    value
                };
                let down = if self.center() && !old_center {
                    self.cr1 & DIR != 0
                } else {
                    down
                };
                self.count = self.pos_of(cnt, down);
                if starting {
                    self.anchor = now;
                }
            }
            CR2 => self.cr2 = value,
            0x44 => {
                if self.bdtr & 0x8000 != 0 && value & 0x8000 == 0 {
                    self.moe_off_at = Some(now);
                }
                if value & 0x8000 != 0 {
                    self.moe_off_at = None;
                }
                self.bdtr = value;
            }
            SMCR => {
                self.smcr = value;
                self.anchor = now;
                self.edge_prescaler = 0;
            }
            DIER => self.dier = value,
            SR => self.sr &= value,
            EGR => {
                let e = if value & 1 != 0 {
                    let prev = self.sr & 1;
                    let e = self.generate_update(now);
                    if self.ug_ticks != 0 && self.cr1 & (URS | UDIS) == 0 {
                        self.sr = (self.sr & !1) | prev;
                        let due = now.saturating_add(
                            u64::from(self.params.clock_divider) * u64::from(self.ug_ticks),
                        );
                        if self.ug.back() != Some(&due) {
                            self.ug.push_back(due);
                        }
                    }
                    e
                } else {
                    Effects::default()
                };
                self.sr |= value & 0x1e;
                return Ok(e);
            }
            CNT => {
                self.count = self.pos_of(u64::from(value), self.down_half(self.count));
                self.anchor = now;
            }
            PSC => self.psc = value & 0xffff,
            RCR if self.params.rep_bits > 0 => {
                self.rcr = value & ((1u32 << self.params.rep_bits) - 1)
            }
            CCMR1 | CCMR2 => {
                self.oc_ref = std::array::from_fn(|ch| self.ref_level(ch, now));
                self.ccmr[((offset - CCMR1) / 4) as usize] = value;
            }
            CCER => {
                for ch in 0..4 {
                    if value & (1 << (ch * 4)) == 0 {
                        self.ic_count[ch] = 0;
                    }
                }
                self.ccer = value;
            }
            CCR1..=CCR4 => {
                let ch = ((offset - CCR1) / 4) as usize;
                if ch < usize::from(self.params.channels) {
                    self.ccr_pre[ch] = value & self.register_mask();
                    if self.ccmr[ch / 2] & (8 << (8 * (ch % 2))) == 0 {
                        self.ccr[ch] = value & self.max();
                    }
                }
            }
            ARR => {
                self.arr = value & self.register_mask();
                if self.cr1 & ARPE == 0 {
                    let cnt = self.cnt_of(self.count);
                    let down = self.down_half(self.count) || self.down();
                    self.active_arr = value & self.max();
                    self.count = self.pos_of(cnt, down);
                }
            }
            0x58 | 0x5c if !self.params.v2 => {}
            0x5c => {
                self.tisel = (value & 15) as u8;
                self.restart_ti(now);
            }
            _ => {
                self.stored.insert(offset, value);
                if self
                    .ti_sources
                    .iter()
                    .any(|s| s.2.is_some_and(|(o, _)| o == offset))
                {
                    self.restart_ti(now);
                }
            }
        }
        self.trigger_refs(now);
        Ok(Effects::default())
    }
}

impl Timed for Timer {
    fn next_deadline(&self) -> Option<u64> {
        let counter = if self.counting() {
            self.event_ticks(self.count % self.cycle())
                .checked_mul(self.tick())
                .and_then(|d| self.anchor.checked_add(d))
        } else {
            None
        };
        let output = (0..usize::from(self.params.channels))
            .filter_map(|ch| self.next_output(ch, self.settled))
            .min();
        counter
            .into_iter()
            .chain(output)
            .chain(self.ti_deadline())
            .chain(self.ug.front().copied().filter(|_| self.clock_on))
            .min()
    }
    fn on_deadline(&mut self) -> Effects {
        let now = self.next_deadline().expect("scheduled deadline");
        self.settled = now;
        while self.ug.front() == Some(&now) {
            self.ug.pop_front();
            self.sr |= 1;
        }
        if self.counting() {
            let p = self.count % self.cycle();
            let ticks = self.event_ticks(p);
            if ticks
                .checked_mul(self.tick())
                .and_then(|d| self.anchor.checked_add(d))
                == Some(now)
            {
                self.anchor = now;
                self.move_ticks(p, ticks);
            }
        }
        self.sync(now);
        if self.ti_deadline() == Some(now) {
            let step = u128::from(self.ti_sources[usize::from(self.tisel)].0);
            self.ti_next = self.ti_next.and_then(|n| n.checked_add(step));
            self.ti_level = !self.ti_level;
            self.sample_input(0, Some(self.ti_level), now);
        }
        self.trigger_refs(now);
        Effects::default()
    }
}

impl Timer {
    fn counter_event(&mut self) -> Effects {
        if self.cr1 & UDIS != 0 {
            return Effects::default();
        }
        if self.repetition > 0 {
            self.repetition -= 1;
            return Effects::default();
        }
        let peak = self.center() && self.count != 0;
        let active_arr = self.active_arr;
        let e = self.update(true);
        if self.cr1 & ARPE == 0 {
            self.active_arr = active_arr;
        }
        if peak {
            self.count = u64::from(self.active_arr);
        }
        if self.cr1 & OPM != 0 {
            self.cr1 &= !CEN;
        }
        e
    }
    fn oc_mode(&self, ch: usize) -> u32 {
        ((self.ccmr[ch / 2] >> (4 + 8 * (ch % 2))) & 7)
            | if self.params.v2 {
                (self.ccmr[ch / 2] >> (13 + 8 * (ch % 2))) & 8
            } else {
                0
            }
    }
    fn output_channel(&self, ch: usize) -> bool {
        ch < usize::from(self.params.channels) && (self.ccmr[ch / 2] >> (8 * (ch % 2))) & 3 == 0
    }
    fn ccs(&self, ch: usize) -> u32 {
        (self.ccmr[ch / 2] >> (8 * (ch % 2))) & 3
    }
    fn sms(&self) -> u32 {
        (self.smcr & 7) | ((self.smcr >> 13) & 8)
    }
    fn encoder(&self) -> bool {
        matches!(self.sms(), 1..=3 | 14 | 15)
    }
    fn edge_prescale(&mut self) -> bool {
        self.edge_prescaler += 1;
        if self.edge_prescaler <= self.active_psc {
            false
        } else {
            self.edge_prescaler = 0;
            true
        }
    }
    fn set_direction(&mut self, up: bool) {
        let cnt = self.cnt_of(self.count);
        self.cr1 = (self.cr1 & !DIR) | if up { 0 } else { DIR };
        self.count = self.pos_of(cnt, !up);
    }
    pub fn input(&mut self, ti: usize, level: Option<bool>, now: u64) -> Effects {
        if ti == 0 && self.params.v2 && self.tisel != 0 {
            return Effects::default();
        }
        self.sample_input(ti, level, now)
    }
    pub(crate) fn consumes_input(&self, ti: usize) -> bool {
        if !self.clock_on
            || ti >= usize::from(self.params.channels)
            || ti == 0 && self.params.v2 && self.tisel != 0
        {
            return false;
        }
        let capture = (0..usize::from(self.params.channels)).any(|ch| {
            self.ccer & (1 << (4 * ch)) != 0
                && match self.ccs(ch) {
                    1 => ch == ti,
                    2 => ch ^ 1 == ti,
                    _ => false,
                }
        });
        capture
            || (self.encoder() && ti < 2)
            || (self.sms() != 0
                && match (self.smcr >> 4) & 7 {
                    4 | 5 => ti == 0,
                    6 => ti == 1,
                    _ => false,
                })
    }
    fn sample_input(&mut self, ti: usize, level: Option<bool>, now: u64) -> Effects {
        self.settled = now;
        if ti >= usize::from(self.params.channels) {
            return Effects::default();
        }
        let old = self.inputs[ti];
        self.inputs[ti] = level;
        let (Some(old), Some(high)) = (old, level) else {
            return Effects::default();
        };
        if old == high || !self.clock_on {
            return Effects::default();
        }
        self.sync(now);
        let edge_ok = |p: bool, np: bool| {
            if p && np {
                true
            } else if p {
                !high
            } else {
                high
            }
        };
        for ch in 0..usize::from(self.params.channels) {
            let src = match self.ccs(ch) {
                1 => ch,
                2 => ch ^ 1,
                _ => continue,
            };
            if src != ti
                || self.ccer & (1 << (ch * 4)) == 0
                || !edge_ok(
                    self.ccer & (2 << (ch * 4)) != 0,
                    self.ccer & (8 << (ch * 4)) != 0,
                )
            {
                continue;
            }
            let div = 1 << ((self.ccmr[ch / 2] >> (2 + 8 * (ch % 2))) & 3);
            self.ic_count[ch] = (self.ic_count[ch] + 1) % div;
            if self.ic_count[ch] != 0 {
                continue;
            }
            self.ccr[ch] = self.cnt_of(self.count) as u32;
            self.ccr_pre[ch] = self.ccr[ch];
            if self.sr & (2 << ch) != 0 {
                self.sr |= 0x200 << ch;
            }
            self.sr |= 2 << ch;
            self.cc_dma(ch);
            if ch == 0 {
                self.trigger_event(3);
            }
        }
        if self.encoder() && ti < 2 {
            if let Some(other) = self.inputs[ti ^ 1] {
                let fp = high ^ (self.ccer & (2 << (ti * 4)) != 0);
                let other = other ^ (self.ccer & (2 << ((ti ^ 1) * 4)) != 0);
                let up = if ti == 0 { fp != other } else { fp == other };
                let counts = match self.sms() {
                    1 | 14 => ti == 0,
                    2 | 15 => ti == 1,
                    _ => true,
                };
                self.set_direction(up);
                if counts
                    && (!matches!(self.sms(), 14 | 15) || other)
                    && self.edge_prescale()
                    && self.cr1 & CEN != 0
                    && self.active_arr != 0
                {
                    return self.move_ticks(self.count % self.cycle(), 1);
                }
            }
            return Effects::default();
        }
        let ts = (self.smcr >> 4) & 7;
        let qualifies = match ts {
            4 => ti == 0,
            5 => ti == 0 && edge_ok(self.ccer & 2 != 0, self.ccer & 8 != 0),
            6 => ti == 1 && edge_ok(self.ccer & 32 != 0, self.ccer & 128 != 0),
            _ => false,
        };
        if self.sms() != 0 && qualifies {
            self.slave_trigger(now)
        } else {
            Effects::default()
        }
    }
    fn slave_trigger(&mut self, position: u64) -> Effects {
        if !self.clock_on {
            return Effects::default();
        }
        self.sr |= 0x40;
        self.dma_event(0x40);
        match self.sms() {
            4 | 8 => {
                let e = self.generate_update(position);
                if self.sms() == 8 {
                    self.cr1 |= CEN;
                }
                e
            }
            6 => {
                if self.cr1 & CEN == 0 {
                    self.anchor = position;
                    self.cr1 |= CEN;
                }
                Effects::default()
            }
            7 if self.cr1 & CEN != 0 && self.active_arr != 0 && self.edge_prescale() => {
                self.move_ticks(self.count % self.cycle(), 1)
            }
            _ => Effects::default(),
        }
    }
    fn matches(&self, ch: usize) -> [Option<(u64, bool, bool)>; 2] {
        let arr = u64::from(self.active_arr);
        let c = u64::from(self.ccr[ch]);
        if !self.center() {
            return [
                Some((
                    if c > arr {
                        0
                    } else if self.down() {
                        arr - c
                    } else {
                        c
                    },
                    true,
                    c <= arr,
                )),
                None,
            ];
        }
        if c >= arr {
            return [Some((arr, true, c == arr)), None];
        }
        let cms = (self.cr1 >> 5) & 3;
        if c == 0 {
            [Some((0, cms & 2 != 0, true)), None]
        } else {
            [
                Some((c, cms & 2 != 0, true)),
                Some((2 * arr - c, cms & 1 != 0, true)),
            ]
        }
    }
    fn event_ticks(&self, p: u64) -> u64 {
        let mut d = self.boundary_ticks(p);
        let cycle = self.cycle();
        for ch in 0..usize::from(self.params.channels) {
            if !self.output_channel(ch) {
                continue;
            }
            for (pos, _, _) in self.matches(ch).into_iter().flatten() {
                let n = (pos + cycle - p) % cycle;
                d = d.min(if n == 0 { cycle } else { n });
            }
        }
        d
    }
    fn ref_level(&self, ch: usize, now: u64) -> bool {
        match self.oc_mode(ch) {
            0..=3 => self.oc_ref[ch],
            4 => false,
            5 => true,
            mode @ (6 | 7) => {
                let arr = u64::from(self.active_arr);
                let c = u64::from(self.ccr[ch]);
                let p = self.position(now);
                let high = if self.center() {
                    c.min(arr) > 0 && (p < c.min(arr) || p >= 2 * arr - c.min(arr))
                } else if self.down() {
                    self.cnt_of(p) <= c
                } else {
                    self.cnt_of(p) < c
                };
                high ^ (mode == 7)
            }
            _ => false,
        }
    }
    pub fn output(&self, ch: usize, complementary: bool, now: u64) -> Option<bool> {
        if ch >= 4 || !self.output_channel(ch) {
            return None;
        }
        let e = self.ccer & (1 << (ch * 4)) != 0;
        let ne = self.ccer & (4 << (ch * 4)) != 0;
        let p = self.ccer & (2 << (ch * 4)) != 0;
        let np = self.ccer & (8 << (ch * 4)) != 0;
        let Some(mask) = self.params.advanced else {
            return (!complementary && e).then(|| self.ref_level(ch, now) ^ p);
        };
        if complementary && mask & (1 << ch) == 0 {
            return None;
        }
        let ossr = self.bdtr & 0x800 != 0;
        if self.bdtr & 0x8000 == 0 {
            if self.bdtr & 0x400 == 0 || !(e || ne) {
                return None;
            }
            if self
                .moe_off_at
                .is_some_and(|t| u128::from(now) < u128::from(t) + u128::from(self.dead_time()))
            {
                return Some(if complementary { np } else { p });
            }
            return Some(self.cr2 & (1 << (8 + 2 * ch + usize::from(complementary))) != 0);
        }
        let dt = if mask & (1 << ch) != 0 {
            self.dead_time()
        } else {
            0
        };
        let ne = ne && mask & (1 << ch) != 0;
        match (e, ne) {
            (false, false) => None,
            (true, true) => Some(
                self.delayed_ref(ch, now, dt, complementary) ^ if complementary { np } else { p },
            ),
            (true, false) => {
                if complementary {
                    ossr.then_some(np)
                } else {
                    Some(self.delayed_ref(ch, now, if ossr { dt } else { 0 }, false) ^ p)
                }
            }
            (false, true) => {
                if complementary {
                    Some(self.delayed_ref(ch, now, if ossr { dt } else { 0 }, false) ^ np)
                } else {
                    ossr.then_some(p)
                }
            }
        }
    }
    fn dead_time(&self) -> u64 {
        let dt = self.bdtr & 255;
        let n = match dt {
            0..=127 => dt,
            128..=191 => (64 + (dt & 63)) * 2,
            192..=223 => (32 + (dt & 31)) * 8,
            _ => (32 + (dt & 31)) * 16,
        };
        u64::from(n) * u64::from(self.params.clock_divider) * (1 << ((self.cr1 >> 8) & 3).min(2))
    }
    fn wave(&self, ch: usize) -> Option<(u128, u128, u128)> {
        if !matches!(self.oc_mode(ch), 6 | 7) {
            return None;
        }
        let arr = u128::from(self.active_arr);
        let c = u128::from(self.ccr[ch]);
        let l = u128::from(self.cycle());
        let (start, len) = if self.center() {
            let c = c.min(arr);
            ((2 * arr - c) % l.max(1), 2 * c)
        } else if self.down() {
            if c >= arr {
                (0, l)
            } else {
                (arr - c, c + 1)
            }
        } else {
            (0, c.min(l))
        };
        let (start, len) = if self.oc_mode(ch) == 7 {
            ((start + len) % l.max(1), l - len)
        } else {
            (start, len)
        };
        let tick = u128::from(self.tick());
        Some((start * tick, len * tick, l * tick))
    }
    fn period_pos(&self, now: u64) -> u128 {
        let tick = u128::from(self.tick());
        let period = u128::from(self.cycle().max(1)) * tick;
        (u128::from(self.count % self.cycle().max(1)) * tick
            + if self.counting() {
                u128::from(now - self.anchor)
            } else {
                0
            })
            % period
    }
    fn delayed_ref(&self, ch: usize, now: u64, dt: u64, neg: bool) -> bool {
        let Some((start, len, per)) = self.wave(ch) else {
            return self.ref_level(ch, now) ^ neg;
        };
        let (start, len) = if neg {
            (start + len, per - len)
        } else {
            (start, len)
        };
        if len == 0 {
            return false;
        }
        if len >= per {
            return true;
        }
        let q = (self.period_pos(now) + per - start % per) % per;
        q >= u128::from(dt) && q < len
    }
    fn next_output(&self, ch: usize, now: u64) -> Option<u64> {
        if !self.output_channel(ch) {
            return None;
        }
        if let Some(t) = self
            .moe_off_at
            .and_then(|t| t.checked_add(self.dead_time()))
            .filter(|t| *t > now)
        {
            return Some(t);
        }
        if !self.counting() || self.params.advanced.is_some() && self.bdtr & 0x8000 == 0 {
            return None;
        }
        let (a, len, per) = self.wave(ch)?;
        if per == 0 {
            return None;
        }
        let pos = self.period_pos(now);
        let dt = u128::from(self.dead_time()).min(per);
        [a, a + len, a + dt, a + len + dt, per]
            .into_iter()
            .filter_map(|c| {
                let c = c % per;
                let d = if c > pos { c - pos } else { c + per - pos };
                u64::try_from(u128::from(now) + d).ok()
            })
            .min()
    }
    fn move_ticks(&mut self, p: u64, ticks: u64) -> Effects {
        let boundary = ticks == self.boundary_ticks(p);
        self.count = (p + ticks) % self.cycle();
        let e = if boundary {
            self.counter_event()
        } else {
            Effects::default()
        };
        for ch in 0..usize::from(self.params.channels) {
            if !self.output_channel(ch) {
                continue;
            }
            for (pos, flag, reference) in self.matches(ch).into_iter().flatten() {
                if pos != self.count % self.cycle().max(1) {
                    continue;
                }
                if flag {
                    self.sr |= 2 << ch;
                    self.cc_dma(ch);
                    if ch == 0 {
                        self.trigger_event(3);
                    }
                }
                if reference {
                    match self.oc_mode(ch) {
                        1 => self.oc_ref[ch] = true,
                        2 => self.oc_ref[ch] = false,
                        3 => self.oc_ref[ch] = !self.oc_ref[ch],
                        _ => {}
                    }
                }
            }
        }
        self.trigger_refs(self.settled);
        e
    }
}

impl IrqSource for Timer {
    fn irq_level(&self) -> bool {
        self.dier & self.sr & 0x5f != 0
    }
}

impl TriggerPort for Timer {
    fn trigger(&mut self, position: u64) -> Effects {
        self.settled = position;
        self.sync(position);
        if (self.smcr >> 4) & 7 == 0 && matches!(self.sms(), 4 | 6 | 7 | 8) {
            self.slave_trigger(position)
        } else {
            Effects::default()
        }
    }
}

impl Resettable for Timer {
    fn reset(&mut self, position: u64) {
        self.cr1 = 0;
        self.cr2 = 0;
        self.smcr = 0;
        self.dier = 0;
        self.sr = 0;
        self.ug.clear();
        self.psc = 0;
        self.active_psc = 0;
        self.arr = self.max();
        self.active_arr = self.arr;
        self.count = 0;
        self.anchor = position;
        self.edge_prescaler = 0;
        self.rcr = 0;
        self.repetition = 0;
        self.ccmr = [0; 2];
        self.ccer = 0;
        self.ccr = [0; 4];
        self.ccr_pre = [0; 4];
        self.oc_ref = [false; 4];
        self.inputs = [None; 4];
        self.ic_count = [0; 4];
        self.bdtr = 0;
        self.moe_off_at = None;
        self.settled = position;
        self.stored.clear();
        self.dreq = 0;
        self.pulses.clear();
        self.last_ref = [false; 4];
        self.tisel = 0;
        self.ti_next = None;
        self.ti_level = false;
    }
}

impl Timer {
    fn width_mask(width: Width) -> u32 {
        match width {
            Width::Byte => 255,
            Width::Half => 65535,
            Width::Word => u32::MAX,
        }
    }
    pub(crate) fn connect_itr(&mut self, port: u8) {
        self.itr_mask |= 1 << port;
    }
    fn selected_trigger_available(&self) -> bool {
        let ts = ((self.smcr >> 4) & 7) | ((self.smcr >> 17) & 24);
        match ts {
            4..=6 => true,
            0..=3 => self.itr_mask & (1 << ts) != 0,
            8..=19 => self.itr_mask & (1 << (ts - 4)) != 0,
            _ => false,
        }
    }
    fn mms(&self) -> u32 {
        ((self.cr2 >> 4) & 7)
            | if self.params.v2 {
                (self.cr2 >> 22) & 8
            } else {
                0
            }
    }
    fn mms2(&self) -> u32 {
        if self.params.v2 {
            (self.cr2 >> 20) & 15
        } else {
            u32::MAX
        }
    }
    fn trigger_event(&mut self, event: u32) {
        if self.mms() == event {
            self.pulses.push(0);
        }
        if self.mms2() == event {
            self.pulses.push(1);
        }
    }
    fn trigger_refs(&mut self, now: u64) {
        for ch in 0..usize::from(self.params.channels) {
            if !self.output_channel(ch) {
                continue;
            }
            let high = self.ref_level(ch, now);
            let changed = high != self.last_ref[ch];
            self.last_ref[ch] = high;
            if !changed {
                continue;
            }
            if high {
                if self.output(ch, false, now).is_some() {
                    self.pulses.push(2 + ch as u8);
                }
                if self.mms() == 4 + ch as u32 {
                    self.pulses.push(0);
                }
                if self.mms2() == 4 + ch as u32 {
                    self.pulses.push(1);
                }
            }
            if ch == 3 && self.mms2() == 10 {
                self.pulses.push(1);
            }
        }
    }
    /// Ordered pulse outbox; caller drains after every state transition.
    pub fn take_triggers(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.pulses)
    }
    pub fn itr(&mut self, port: u8, now: u64) -> Effects {
        self.settled = now;
        self.sync(now);
        let ts = ((self.smcr >> 4) & 7) | ((self.smcr >> 17) & 24);
        let selected = match ts {
            0..=3 => Some(ts),
            8..=19 => Some(ts - 4),
            _ => None,
        };
        if selected == Some(u32::from(port)) && matches!(self.sms(), 4 | 6 | 7 | 8) {
            self.slave_trigger(now)
        } else {
            Effects::default()
        }
    }

    /// Caller settles pending events before changing clock-domain inputs.
    pub fn set_clock(&mut self, on: bool, divider: u32, now: u64) {
        assert!(divider > 0);
        if self.clock_on == on && self.params.clock_divider == divider {
            return;
        }
        self.sync(now);
        if self.clock_on != on {
            self.anchor = now;
        }
        for due in &mut self.ug {
            let left = if self.clock_on {
                due.saturating_sub(now)
            } else {
                *due
            };
            let ticks = (left.saturating_mul(u64::from(divider)))
                .div_ceil(u64::from(self.params.clock_divider));
            *due = if on { now.saturating_add(ticks) } else { ticks };
        }
        self.clock_on = on;
        self.params.clock_divider = divider;
        self.settled = now;
        self.restart_ti(now);
    }
    pub fn set_ti1_source(
        &mut self,
        selection: u8,
        num: u64,
        den: u64,
        gate: Option<(u32, u8)>,
        now: u64,
    ) {
        assert!(
            selection > 0
                && selection < 16
                && den > 0
                && gate.is_none_or(|(o, b)| o < 0x400 && o % 4 == 0 && b < 32)
        );
        if self.ti_sources[usize::from(selection)] == (num, den, gate) {
            return;
        }
        self.ti_sources[usize::from(selection)] = (num, den, gate);
        if selection == self.tisel {
            self.restart_ti(now);
        }
    }
    fn restart_ti(&mut self, now: u64) {
        self.ti_level = false;
        let (num, den, gate) = self.ti_sources[usize::from(self.tisel)];
        let active = self.params.v2
            && self.tisel != 0
            && self.clock_on
            && num > 0
            && gate.is_none_or(|(o, b)| self.stored.get(&o).copied().unwrap_or(0) & (1 << b) != 0);
        self.ti_next = active.then(|| u128::from(now) * u128::from(den) + u128::from(num));
        if self.tisel != 0 {
            self.inputs[0] = Some(false);
        }
    }
    fn ti_deadline(&self) -> Option<u64> {
        let den = u128::from(self.ti_sources[usize::from(self.tisel)].1);
        u64::try_from(self.ti_next?.div_ceil(den)).ok()
    }
    fn dma_event(&mut self, mask: u32) {
        self.dreq |= mask & (self.dier >> 8);
    }
    fn cc_dma(&mut self, ch: usize) {
        if self.cr2 & 8 == 0 {
            self.dma_event(2 << ch);
        }
    }
    /// 0=UP, 1..=4=CC1..CC4, 6=TRIG. No transfer is performed by the timer.
    pub fn dma_request(&self, port: u8) -> bool {
        port < 7 && self.clock_on && self.dreq & (self.dier >> 8) & (1 << port) != 0
    }
    pub fn dma_ack(&mut self, port: u8) {
        if port < 7 {
            self.dreq &= !(1 << port);
        }
    }
    pub fn irq_port(&self, port: u8) -> bool {
        match port {
            0 => self.irq_level(),
            1 => self.dier & self.sr & 1 != 0,
            2 => self.dier & self.sr & 0x1e != 0,
            3 => self.dier & self.sr & 0x40 != 0,
            _ => false,
        }
    }

    fn register_mask(&self) -> u32 {
        if self.params.bits == 32 {
            u32::MAX
        } else if self.params.v2 {
            0xfffff
        } else {
            0xffff
        }
    }
}
