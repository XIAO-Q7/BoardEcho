//! STM32 RNG with deterministic test data, never a physical entropy source.
//! Explicit kernel clocks use paced refill; legacy bindings remain immediate.
use crate::component::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RngFault {
    Seed,
    Clock,
}
#[derive(Clone, Copy, Debug)]
pub struct RngParams {
    pub v1: bool,
    pub seed: u64,
    pub fault: Option<RngFault>,
}
impl Default for RngParams {
    fn default() -> Self {
        Self {
            v1: false,
            seed: 0x5eed_0123_4567_89ab,
            fault: None,
        }
    }
}
#[derive(Clone, Debug)]
pub struct Rng {
    params: RngParams,
    cr: u32,
    htcr: u32,
    sr_err: u32,
    state: u64,
    ratio: Option<f64>,
    due: Option<u64>,
    word: Option<u32>,
    nscr: u32,
    clock_on: bool,
    pll48_ok: bool,
    pub words: u64,
    log: Vec<(u64, String)>,
}
const CONF: u32 = (0x3f << 20) | (0xf << 16) | (7 << 13) | (1 << 12) | (0xf << 8) | (1 << 5);
const CONDRST: u32 = 1 << 30;
const LOCK: u32 = 1 << 31;
impl Rng {
    pub fn new(params: RngParams) -> Self {
        Self {
            params,
            cr: if params.v1 { 0 } else { 0x0080_0d00 },
            htcr: if params.v1 { 0 } else { 0x72ac },
            sr_err: 0,
            state: params.seed.max(1),
            ratio: None,
            due: None,
            word: None,
            nscr: 0x3ffff,
            clock_on: true,
            pll48_ok: false,
            words: 0,
            log: Vec::new(),
        }
    }
    // A bound independent kernel clock opts into paced, single-word DR.
    pub(crate) fn set_kernel(&mut self, on: bool, ratio: f64, now: u64) {
        if self.ratio.is_none() {
            self.cr = 0x00871f00;
        }
        if self.ratio != Some(ratio) || self.clock_on != on {
            self.due = None;
        }
        self.ratio = Some(ratio);
        self.clock_on = on;
        self.schedule(now);
    }
    fn schedule(&mut self, now: u64) {
        let Some(ratio) = self.ratio else {
            return;
        };
        if !self.running() || ratio == 0. || self.sr_err & 6 != 0 || self.word.is_some() {
            self.due = None;
            return;
        }
        if self.due.is_none() {
            let divisor = 1 << ((self.cr >> 16) & 15);
            self.due = now.checked_add((40. * ratio * f64::from(divisor)).ceil().max(1.) as u64);
        }
    }
    pub fn set_clock(&mut self, on: bool) {
        self.set_clock_domain(on, self.pll48_ok);
    }
    pub fn set_clock_domain(&mut self, on: bool, pll48_ok: bool) {
        self.clock_on = on;
        if self.params.v1 {
            self.pll48_ok = pll48_ok;
            self.update_v1_errors();
        }
    }
    fn update_v1_errors(&mut self) {
        // Current error flags follow the clock; interrupt flags latch on assertion.
        let mut current = 0;
        if self.running() {
            if !self.pll48_ok || self.params.fault == Some(RngFault::Clock) {
                current |= 2;
            }
            if self.params.fault == Some(RngFault::Seed) {
                current |= 4;
            }
        }
        let rising = current & !self.sr_err;
        self.sr_err = (self.sr_err & 0x60) | current | (rising << 4);
    }
    pub fn take_log(&mut self) -> Vec<(u64, String)> {
        std::mem::take(&mut self.log)
    }
    fn next(&mut self) -> u32 {
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        (x.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 32) as u32
    }
    fn running(&self) -> bool {
        self.cr & 4 != 0 && self.cr & CONDRST == 0 && self.clock_on
    }
    fn status(&self) -> u32 {
        self.sr_err
            | u32::from(
                self.running()
                    && self.sr_err & 6 == 0
                    && (self.ratio.is_none() || self.word.is_some()),
            )
    }
    pub fn irq_level(&self) -> bool {
        self.cr & 8 != 0 && self.status() & 0x61 != 0
    }
}
impl MmioDevice for Rng {
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        super::access::check(o, a, 0x400)?;
        let v = match o & !3 {
            0 => self.cr,
            4 => self.status(),
            8 => self.word.unwrap_or(0),
            12 if self.ratio.is_some() => self.nscr,
            16 => self.htcr,
            _ => 0,
        };
        Ok(super::access::extract(v, o, a.width))
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        super::access::check(o, a, 0x400)?;
        if o & !3 == 8 && self.status() & 1 != 0 {
            self.words += 1;
            if let Some(v) = self.word.take() {
                self.schedule(a.position);
                return Ok(super::access::extract(v, o, a.width));
            }
            let mut v = self.next();
            while self.params.v1 && v == 0 {
                v = self.next();
            }
            Ok(super::access::extract(v, o, a.width))
        } else {
            self.peek(o, a)
        }
    }
    fn write(&mut self, o: u32, v: u32, a: Access) -> Result<Effects, AccessError> {
        super::access::check(o, a, 0x400)?;
        if !self.clock_on {
            return Ok(Effects::default());
        }
        let v = super::access::payload(v, o, a.width);
        match o & !3 {
            0 if self.params.v1 => {
                self.cr = v & 0x0c;
                self.update_v1_errors();
            }
            0 => {
                let locked = self.cr & LOCK != 0;
                let conf_ok = !locked && (v & CONDRST != 0 || self.cr & CONDRST != 0);
                let conf = if conf_ok { v & CONF } else { self.cr & CONF };
                let lock = if locked { LOCK } else { v & LOCK };
                let was_on = self.running();
                self.cr = conf | lock | (v & (4 | 8 | CONDRST | 128));
                if !conf_ok && v & CONF != self.cr & CONF {
                    self.log.push((
                        a.position,
                        format!(
                            "CR configuration bits ignored: write them with CONDRST=1{}",
                            if locked { " (CONFIGLOCK set)" } else { "" }
                        ),
                    ));
                }
                if self.running() && !was_on {
                    if let Some(fault) = self.params.fault {
                        self.sr_err = match fault {
                            RngFault::Seed => 0x44,
                            RngFault::Clock => 0x22,
                        };
                    }
                }
            }
            4 => self.sr_err &= !(!v & 0x60),
            12 if self.ratio.is_some() && self.cr & CONDRST != 0 && self.cr & LOCK == 0 => {
                self.nscr = v & 0x3ffff
            }
            16 if !self.params.v1 && self.cr & CONDRST != 0 && self.cr & LOCK == 0 => self.htcr = v,
            _ => {}
        }
        if !self.running() {
            self.word = None;
            self.due = None;
        }
        self.schedule(a.position);
        Ok(Effects::default())
    }
    fn access_limitation(&self, _o: u32, v: Option<u32>, _a: Access) -> Option<AccessLimitation> {
        (v.is_some() && !self.clock_on).then_some(AccessLimitation::ClockDisabledWrite)
    }
}
impl Timed for Rng {
    fn next_deadline(&self) -> Option<u64> {
        self.due
    }
    fn on_deadline(&mut self) -> Effects {
        if self.due.take().is_some() {
            self.word = Some(self.next());
        }
        Effects::default()
    }
}
impl Resettable for Rng {
    fn reset(&mut self, _now: u64) {
        let on = self.clock_on;
        let pll48 = self.pll48_ok;
        let kernel = self.ratio;
        *self = Self::new(self.params);
        if let Some(ratio) = kernel {
            self.set_kernel(on, ratio, 0);
        }
        self.clock_on = on;
        self.pll48_ok = pll48;
    }
}
