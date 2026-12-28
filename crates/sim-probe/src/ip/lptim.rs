//! Low-power timer clocked in its selected kernel domain. Advance directly
//! between compare/reload events, retaining the fractional tick on clock changes.
use super::access;
use crate::component::*;

const IRQ_BITS: u32 = 0x0108_33ff;
const UE: u32 = 1 << 7;
const UEDE: u32 = 1 << 23;
const ARRM: u32 = 2;
const PRELOAD: u32 = 1 << 22;
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Reload {
    arr: u32,
    cc: [u32; 2],
    rcr: u32,
}
#[derive(Clone, Debug)]
pub struct Lptim {
    cfgr: u32,
    cfgr2: u32,
    ccmr: u32,
    cr: u32,
    dier: u32,
    isr: u32,
    reload: Reload,
    active: Reload,
    latch_on_wrap: bool,
    cnt: u32,
    rep: u32,
    running: bool,
    single: bool,
    dma_pending: bool,
    on: bool,
    ratio: f64,
    phase: f64,
    now: u64,
}
impl Default for Lptim {
    fn default() -> Self {
        let reload = Reload {
            arr: 1,
            ..Default::default()
        };
        Self {
            cfgr: 0,
            cfgr2: 0,
            ccmr: 0,
            cr: 0,
            dier: 0,
            isr: 0,
            reload,
            active: reload,
            latch_on_wrap: false,
            cnt: 0,
            rep: 0,
            running: false,
            single: false,
            dma_pending: false,
            on: true,
            ratio: 1.0,
            phase: 0.0,
            now: 0,
        }
    }
}
impl Lptim {
    fn period(&self) -> Option<f64> {
        (self.running && self.on && self.ratio > 0.0 && self.cfgr & (1 | 1 << 23 | 1 << 24) == 0)
            .then(|| self.ratio * f64::from(1 << ((self.cfgr >> 9) & 7)))
    }
    fn distance(&self, value: u32) -> u64 {
        let period = u64::from(self.active.arr) + 1;
        let diff = (u64::from(value) + period - u64::from(self.cnt)) % period;
        if diff == 0 {
            period
        } else {
            diff
        }
    }
    fn sync(&mut self, now: u64) {
        if let Some(period) = self.period() {
            let total = self.phase + now.saturating_sub(self.now) as f64 / period;
            let mut ticks = total.floor() as u64;
            self.phase = total.fract();
            while ticks > 0 && self.running {
                let arr = self.active.arr;
                let cycle = u64::from(arr) + 1;
                let to_match = self.distance(arr);
                let to_update = to_match + u64::from(self.rep) * cycle;
                let mut n = ticks;
                if self.single {
                    n = n.min(cycle - u64::from(self.cnt));
                }
                // An ARR match is observable for a full tick. A preloaded
                // period starts at zero on the following wrap.
                let latch_at = if self.latch_on_wrap { 1 } else { to_update + 1 };
                if self.reload != self.active {
                    n = n.min(latch_at);
                }
                for (i, flag) in [1, 1 << 9].into_iter().enumerate() {
                    let cc = self.active.cc[i];
                    if cc <= arr && n >= self.distance(cc) {
                        self.isr |= flag;
                    }
                }
                if self.single && n == cycle - u64::from(self.cnt) {
                    self.running = false;
                    self.phase = 0.0;
                }
                self.cnt = ((u64::from(self.cnt) + n) % cycle) as u32;
                if n >= to_match {
                    self.isr |= ARRM;
                    let matches = 1 + (n - to_match) / cycle;
                    if n >= to_update {
                        self.isr |= UE;
                        self.dma_pending = true;
                        self.latch_on_wrap = self.reload != self.active;
                        let after = matches - 1 - u64::from(self.rep);
                        self.rep =
                            self.reload.rcr - (after % (u64::from(self.reload.rcr) + 1)) as u32;
                    } else {
                        self.rep -= matches as u32;
                    }
                }
                if self.latch_on_wrap && n >= latch_at {
                    self.active = self.reload;
                    self.latch_on_wrap = false;
                }
                ticks -= n;
            }
        }
        self.now = now;
    }
    pub fn set_clock(&mut self, on: bool, ratio: f64, now: u64) {
        self.sync(now);
        self.on = on;
        self.ratio = ratio;
    }
    pub(crate) fn output(&self, ch: usize) -> Option<bool> {
        let cc = self.ccmr >> (16 * ch);
        if !self.on || !self.running || cc & 3 != 2 {
            return None;
        }
        Some((self.cnt > self.active.cc[ch]) ^ (cc & 4 != 0) ^ (self.cfgr & (1 << 21) != 0))
    }
    pub fn irq_level(&self) -> bool {
        self.on && self.isr & self.dier & IRQ_BITS != 0
    }
    pub fn dma_request(&self, port: u8) -> bool {
        port == 0 && self.on && self.dier & UEDE != 0 && self.dma_pending
    }
    pub fn dma_ack(&mut self) {
        self.dma_pending = false;
    }
    fn reg(&self, w: u32) -> u32 {
        match w {
            0 => self.isr,
            8 => self.dier,
            12 => self.cfgr,
            16 => self.cr,
            0x14 => self.reload.cc[0],
            0x18 => self.reload.arr,
            0x1c => self.cnt,
            0x24 => self.cfgr2,
            0x28 => self.reload.rcr,
            0x2c => self.ccmr,
            0x34 => self.reload.cc[1],
            _ => 0,
        }
    }
}
impl Timed for Lptim {
    fn next_deadline(&self) -> Option<u64> {
        let period = self.period()?;
        let arr = self.active.arr;
        let mut ticks = None;
        let mut consider = |n: u64| ticks = Some(ticks.map_or(n, |old: u64| old.min(n)));
        for (i, flag) in [1, 1 << 9].into_iter().enumerate() {
            if self.output(i).is_some() && self.active.cc[i] < arr {
                consider(self.distance(self.active.cc[i] + 1));
                consider(self.distance(0));
            }
            if self.isr & flag == 0 && self.active.cc[i] <= arr {
                consider(self.distance(self.active.cc[i]));
            }
        }
        if self.isr & ARRM == 0 {
            consider(self.distance(arr));
        }
        if self.isr & UE == 0
            || self.dier & UEDE != 0 && !self.dma_pending
            || self.reload != self.active
        {
            consider(self.distance(arr) + u64::from(self.rep) * (u64::from(arr) + 1));
        }
        if self.latch_on_wrap {
            consider(1);
        }
        if self.single {
            consider(u64::from(arr - self.cnt) + 1);
        }
        self.now
            .checked_add(((ticks? as f64 - self.phase) * period).ceil().max(1.0) as u64)
    }
    fn on_deadline(&mut self) -> Effects {
        if let Some(t) = self.next_deadline() {
            self.sync(t);
        }
        Effects::default()
    }
}
impl MmioDevice for Lptim {
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        access::check(o, a, 0x400)?;
        let mut view = self.clone();
        view.sync(a.position);
        Ok(access::extract(view.reg(o & !3), o, a.width))
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        access::check(o, a, 0x400)?;
        self.sync(a.position);
        let v = self.reg(o & !3);
        if o & !3 == 0x1c && self.cr & 16 != 0 {
            self.cnt = 0;
            self.phase = 0.0;
        }
        Ok(access::extract(v, o, a.width))
    }
    fn write(&mut self, o: u32, v: u32, a: Access) -> Result<Effects, AccessError> {
        access::check(o, a, 0x400)?;
        self.sync(a.position);
        let w = o & !3;
        let bits = access::payload(v, o, a.width);
        let v = self.reg(w) & !access::payload(u32::MAX, o, a.width) | bits;
        let en = self.cr & 1 != 0;
        match w {
            4 => {
                self.isr &= !bits;
                if bits & UE != 0 {
                    self.dma_pending = false;
                }
            }
            8 if en => {
                self.dier = v & (IRQ_BITS | UEDE | 1 << 16 | 1 << 25);
                self.isr |= 1 << 24;
            }
            12 if !en => self.cfgr = v,
            0x24 if !en => self.cfgr2 = v,
            0x2c => self.ccmr = v,
            16 => {
                self.cr = v & 17;
                if self.cr & 1 == 0 {
                    self.running = false;
                    self.cnt = 0;
                    self.phase = 0.0;
                } else if en && bits & 6 != 0 {
                    self.single = bits & 2 != 0;
                    self.running = true;
                    self.cnt = 0;
                    self.rep = self.reload.rcr;
                    self.active = self.reload;
                    self.latch_on_wrap = false;
                    self.phase = 0.0;
                }
                if bits & 8 != 0 {
                    self.cnt = 0;
                    self.phase = 0.0;
                }
            }
            0x14 | 0x18 | 0x28 | 0x34 if en => {
                self.isr |= match w {
                    0x14 => {
                        self.reload.cc[0] = v & 65535;
                        8
                    }
                    0x18 => {
                        self.reload.arr = v & 65535;
                        16
                    }
                    0x28 => {
                        self.reload.rcr = v & 255;
                        1 << 8
                    }
                    _ => {
                        self.reload.cc[1] = v & 65535;
                        1 << 19
                    }
                };
                if !self.running || self.cfgr & PRELOAD == 0 {
                    self.active = self.reload;
                    self.cnt = self.cnt.min(self.active.arr);
                }
            }
            _ => {}
        }
        Ok(Effects::default())
    }
}
impl Resettable for Lptim {
    fn reset(&mut self, now: u64) {
        *self = Self {
            on: self.on,
            ratio: self.ratio,
            now,
            ..Default::default()
        };
    }
}

#[cfg(test)]
#[path = "lptim_tests.rs"]
mod tests;
