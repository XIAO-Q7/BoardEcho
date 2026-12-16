//! Low-speed LEDC. Timer ticks count source *edges*; DIV's fractional carry
//! and the channel's fractional duty accumulator are independent.
pub(in crate::chip::esp32s3) const BASE: u64 = 0x6001_9000;
const UP: u32 = 1 << 25;
const RESET: u32 = 1 << 23;
const PAUSE: u32 = 1 << 22;
const PAIR: u32 = PAUSE - 1;
const IRQ: u32 = 0xfffff;
const START: u32 = 1 << 31;

#[derive(Clone, PartialEq)]
struct Timer {
    shadow: u32,
    active: u32,
    pending: Option<u32>,
    count: u32,
    carry: u8,
    edges: u32,
}
impl Default for Timer {
    fn default() -> Self {
        Self {
            shadow: RESET,
            active: 0,
            pending: None,
            count: 0,
            carry: 0,
            edges: 0,
        }
    }
}
impl Timer {
    fn supported(pair: u32) -> bool {
        pair <= PAIR && pair & 15 != 15 && (pair & 15 == 0 || pair >> 4 == 0 || pair >> 4 >= 256)
    }
    fn period(&self) -> u32 {
        1 << (self.active & 15)
    }
    fn configured(&self) -> bool {
        self.active & 15 != 0 && self.active >> 4 >= 256
    }
    fn running(&self) -> bool {
        self.configured() && self.shadow & (PAUSE | RESET) == 0
    }
    fn bootstrap(&self) -> bool {
        !self.configured() || self.shadow & RESET != 0
    }
    fn install(&mut self) {
        if let Some(pair) = self.pending.take() {
            // Publishing zero resolution stops the divider at this wrap,
            // even if its fractional divisor was left unchanged.
            if pair >> 4 != self.active >> 4 || pair & 15 == 0 {
                self.edges = 0;
                self.carry = 0;
            }
            self.active = pair;
        }
    }
    fn cost(&self, ticks: u32) -> u64 {
        (u64::from(ticks) * u64::from(self.active >> 4) + u64::from(self.carry)) / 256
    }
    // Caller bounds the interval by the first wrap (at most 16384 ticks).
    fn advance(&mut self, edges: u64) -> bool {
        let total = u64::from(self.edges) + edges;
        let ticks = ((total + 1) * 256 - 1 - u64::from(self.carry)) / u64::from(self.active >> 4);
        let ticks = u32::try_from(ticks).expect("bounded LEDC interval");
        self.edges = (total - self.cost(ticks)) as u32;
        self.carry = self
            .carry
            .wrapping_add((ticks * (self.active >> 4 & 255)) as u8);
        self.count += ticks;
        if self.count == self.period() {
            self.count = 0;
            self.install();
            true
        } else {
            false
        }
    }
}
#[derive(Clone, Copy, Default, PartialEq)]
struct Compare {
    timer: u8,
    enable: bool,
    overflow: bool,
    h: u32,
}
#[derive(Clone, Copy, PartialEq)]
struct Publication {
    cmp: Compare,
    duty: Option<u32>,
}
#[derive(Clone, PartialEq)]
struct Fade {
    timer: u8,
    command: u32,
    steps: u32,
    cycles: u32,
    full: bool,
}
impl Fade {
    fn cycles(command: u32) -> u32 {
        ((command >> 10) & 1023).max(1)
    }
}
#[derive(Clone, PartialEq)]
struct Channel {
    conf: u32,
    h: u32,
    duty: u32,
    command: u32,
    cmd_dirty: bool,
    duty_dirty: bool,
    cmp: Compare,
    pending: Option<Publication>,
    live: u32,
    fade: Option<Fade>,
    period_duty: u32,
    width: u32,
    fraction: u8,
    overflows: u16,
}
impl Default for Channel {
    fn default() -> Self {
        Self {
            conf: 0,
            h: 0,
            duty: 0,
            command: 1 << 30,
            cmd_dirty: false,
            duty_dirty: false,
            cmp: Compare::default(),
            pending: None,
            live: 0,
            fade: None,
            period_duty: 0,
            width: 0,
            fraction: 0,
            overflows: 0,
        }
    }
}
impl Channel {
    fn publish(&mut self) {
        let cmp = Compare {
            timer: (self.conf & 3) as u8,
            enable: self.conf & 4 != 0,
            overflow: self.conf & 0x8000 != 0,
            h: self.h,
        };
        let mut duty = self.pending.and_then(|p| p.duty);
        if self.duty_dirty {
            duty = Some(self.duty);
        }
        if self.cmd_dirty {
            self.fade = None;
            if self.command & START != 0 {
                self.live = self.duty;
                duty = None;
                self.fade = Some(Fade {
                    timer: cmp.timer,
                    command: self.command,
                    steps: (self.command >> 20) & 1023,
                    cycles: Fade::cycles(self.command),
                    full: false,
                });
            }
        } else if let Some(f) = &mut self.fade {
            if f.timer != cmp.timer {
                f.timer = cmp.timer;
                f.full = false;
            }
        }
        self.cmd_dirty = false;
        self.duty_dirty = false;
        self.pending = (cmp != self.cmp || duty.is_some()).then_some(Publication { cmp, duty });
    }
    fn boundary(&mut self, wraps: u8, starts: u8, n: usize) -> u32 {
        let mut raw = 0;
        let bit = 1 << self.cmp.timer;
        let old_wrap = wraps & bit != 0;
        let due = wraps | starts;
        if old_wrap && self.cmp.overflow {
            self.overflows += 1;
            if u32::from(self.overflows) > (self.conf >> 5 & 1023) {
                self.overflows = 0;
                raw |= 1 << (12 + n);
            }
        }
        let commit = self.pending.is_some_and(|p| due & (1 << p.cmp.timer) != 0);
        if !commit && due & bit == 0 {
            return raw;
        }
        let old_timer = self.cmp.timer;
        if commit {
            let p = self.pending.take().unwrap();
            self.cmp = p.cmp;
            if !self.cmp.overflow {
                self.overflows = 0;
            }
            if let Some(d) = p.duty {
                self.live = d;
            }
        }
        let reset = starts & (1 << self.cmp.timer) != 0;
        if reset || self.cmp.timer != old_timer {
            self.fraction = 0;
        }
        if let Some(f) = &mut self.fade {
            if f.timer == self.cmp.timer {
                if f.full && old_wrap && !reset && f.timer == old_timer && f.steps != 0 {
                    f.cycles -= 1;
                    if f.cycles == 0 {
                        let step = (f.command & 1023) << 4;
                        self.live = if f.command & (1 << 30) != 0 {
                            (self.live + step).min(0x7ffff)
                        } else {
                            self.live.saturating_sub(step)
                        };
                        f.cycles = Fade::cycles(f.command);
                        f.steps -= 1;
                    }
                }
                f.full = true;
                if f.steps == 0 && !reset {
                    self.fade = None;
                    if !self.cmd_dirty {
                        self.command &= !START;
                    }
                    raw |= 1 << (4 + n);
                }
            }
        }
        if self.fade.as_ref().is_none_or(|f| f.timer == self.cmp.timer) {
            self.period_duty = self.live;
        }
        let sum = u32::from(self.fraction) + self.period_duty;
        self.width = sum >> 4;
        self.fraction = (sum & 15) as u8;
        raw
    }
    fn level(&self, t: &Timer) -> bool {
        if !self.cmp.enable {
            return self.conf & 8 != 0;
        }
        let p = t.period();
        let h = self.cmp.h;
        h < p && (t.count + p - h) % p < self.width
    }
}
#[derive(Clone, PartialEq)]
pub(in crate::chip::esp32s3) struct Ledc {
    timers: [Timer; 4],
    channels: [Channel; 8],
    conf: u32,
    raw: u32,
    ena: u32,
    date: u32,
    // Source grid origin. Paused timers retain divider state while still
    // sharing the oscillator's edge grid when they resume.
    origin: u64,
    running: u8,
    pub(in crate::chip::esp32s3) data: u8,
}
impl Default for Ledc {
    fn default() -> Self {
        Self {
            timers: Default::default(),
            channels: Default::default(),
            conf: 0,
            raw: 0,
            ena: 0,
            date: 0x19040200,
            origin: 0,
            running: 0,
            data: 0,
        }
    }
}
impl Ledc {
    pub(in crate::chip::esp32s3) fn irq(&self) -> bool {
        self.raw & self.ena != 0
    }
    pub(in crate::chip::esp32s3) fn ticking(&self) -> bool {
        self.running != 0 && self.conf & 3 != 0
    }
    pub(in crate::chip::esp32s3) fn source(&self) -> u32 {
        self.conf & 3
    }
    pub(in crate::chip::esp32s3) fn epoch(&mut self, now: u64, divider: bool) {
        self.origin = now;
        if divider {
            for t in &mut self.timers {
                t.edges = 0;
                t.carry = 0;
            }
        }
    }
    fn rate(&self, apb: u64, rtc: u32) -> Option<(u64, u64)> {
        match self.source() {
            1 => Some((apb, 1)),
            2 if rtc & 0x440 == 0x400 => Some((192, 7)),
            3 => Some((12, 1)),
            _ => None,
        }
    }
    fn credit(&self, now: u64, p: u64, s: u64) -> u64 {
        ((now - self.origin) % p) * s % p
    }
    fn run_mask(&self) -> u8 {
        self.timers
            .iter()
            .enumerate()
            .fold(0, |m, (i, t)| m | u8::from(t.running()) << i)
    }
    fn levels(&self) -> u8 {
        self.channels.iter().enumerate().fold(0, |m, (i, c)| {
            m | u8::from(c.level(&self.timers[usize::from(c.cmp.timer)])) << i
        })
    }
    pub(in crate::chip::esp32s3) fn distance(&self, now: u64, apb: u64, rtc: u32) -> Option<u64> {
        #[cfg(test)]
        super::p8_idle_controls::work(0);
        let (p, s) = self.rate(apb, rtc)?;
        let a = self.credit(now, p, s);
        self.timers
            .iter()
            .enumerate()
            .filter(|(i, _)| self.running & (1 << i) != 0)
            .map(|(i, t)| {
                let period = t.period();
                let mut k = period - t.count;
                for c in &self.channels {
                    if usize::from(c.cmp.timer) != i
                        || !c.cmp.enable
                        || c.width == 0
                        || c.width >= period
                        || c.cmp.h >= period
                    {
                        continue;
                    }
                    for cmp in [c.cmp.h, (c.cmp.h + c.width) % period] {
                        if cmp > t.count {
                            k = k.min(cmp - t.count);
                        }
                    }
                }
                ((t.cost(k) - u64::from(t.edges)) * p - a).div_ceil(s)
            })
            .min()
    }
    pub(in crate::chip::esp32s3) fn advance(&mut self, now: u64, q: u64, apb: u64, rtc: u32) {
        let Some((p, s)) = self.rate(apb, rtc) else {
            return;
        };
        let edges =
            (u128::from(self.credit(now, p, s)) + u128::from(q) * u128::from(s)) / u128::from(p);
        if edges == 0 {
            return;
        }
        let mut wraps = 0;
        for (i, t) in self.timers.iter_mut().enumerate() {
            if self.running & (1 << i) != 0
                && t.advance(edges.try_into().expect("bounded LEDC source edges"))
            {
                wraps |= 1 << i;
            }
        }
        if wraps != 0 {
            #[cfg(test)]
            super::p8_idle_controls::work(1);
            self.raw |= u32::from(wraps);
            for (i, c) in self.channels.iter_mut().enumerate() {
                self.raw |= c.boundary(wraps, 0, i);
            }
            self.running = self.run_mask();
        }
        self.data = self.levels();
    }
    pub(in crate::chip::esp32s3) fn peek(&self, off: u32) -> Option<u32> {
        if off & 3 != 0 {
            return None;
        }
        Some(match off {
            0..0xa0 => {
                let c = &self.channels[(off / 20) as usize];
                match off % 20 {
                    0 => c.conf,
                    4 => c.h,
                    8 => c.duty,
                    12 => c.command,
                    _ => c.live,
                }
            }
            0xa0..0xc0 => {
                let t = &self.timers[((off - 0xa0) / 8) as usize];
                if off & 4 == 0 {
                    t.shadow
                } else {
                    t.count
                }
            }
            0xc0 => self.raw,
            0xc4 => self.raw & self.ena,
            0xc8 => self.ena,
            0xcc => 0,
            0xd0 => self.conf,
            0xfc => self.date,
            _ => return None,
        })
    }
    pub(in crate::chip::esp32s3) fn write(
        &mut self,
        off: u32,
        v: u32,
        now: u64,
    ) -> Result<(), &'static str> {
        if off & 3 != 0 {
            return Err("unaligned LEDC register");
        }
        match off {
            0..0xa0 => {
                let i = (off / 20) as usize;
                let c = &mut self.channels[i];
                match off % 20 {
                    0 => {
                        c.conf = v & 0xffef;
                        if v & (1 << 16) != 0 {
                            c.overflows = 0;
                        }
                        if v & 16 != 0 {
                            c.publish();
                            let t = (v & 3) as usize;
                            if self.timers[t].bootstrap() {
                                c.boundary(0, 1 << t, i);
                            }
                        }
                    }
                    4 => c.h = v & 0x3fff,
                    8 => {
                        c.duty = v & 0x7ffff;
                        c.duty_dirty = true;
                    }
                    12 => {
                        c.command = v;
                        c.cmd_dirty = true;
                    }
                    _ => return Err("read-only LEDC duty"),
                }
            }
            0xa0..0xc0 if off & 4 == 0 => {
                let i = ((off - 0xa0) / 8) as usize;
                let t = &mut self.timers[i];
                let pair = v & PAIR;
                if v & (1 << 24) != 0 || v & UP != 0 && !Timer::supported(pair) {
                    return Err("unsupported LEDC timer divider or source");
                }
                let bootstrap = t.bootstrap();
                let was_reset = t.shadow & RESET != 0;
                t.shadow = v & 0xffffff;
                if v & UP != 0 {
                    t.pending = Some(pair);
                }
                if bootstrap || v & RESET != 0 {
                    t.install();
                    t.count = 0;
                    t.edges = 0;
                    t.carry = 0;
                    if was_reset != (v & RESET != 0) || v & UP != 0 {
                        for (n, c) in self.channels.iter_mut().enumerate() {
                            self.raw |= c.boundary(0, 1 << i, n);
                        }
                    }
                }
                self.running = self.run_mask();
            }
            0xc8 => self.ena = v & IRQ,
            0xcc => self.raw &= !(v & IRQ),
            0xd0 => {
                if self.source() != v & 3 {
                    self.epoch(now, true);
                }
                self.conf = v & 0x80000003;
            }
            0xfc => self.date = v,
            _ => return Err("unknown or read-only LEDC register"),
        }
        self.data = self.levels();
        Ok(())
    }
    pub(in crate::chip::esp32s3) fn valid(&self, now: u64, reset: bool) -> bool {
        if reset {
            return self == &Self::default();
        }
        self.origin <= now
            && self.conf & !0x80000003 == 0
            && (self.raw | self.ena) & !IRQ == 0
            && self.timers.iter().all(|t| {
                t.shadow & !0xffffff == 0
                    && Timer::supported(t.active)
                    && t.pending.is_none_or(Timer::supported)
                    && t.count < t.period()
                    && (!t.bootstrap()
                        || t.count == 0 && t.edges == 0 && t.carry == 0 && t.pending.is_none())
                    && (!t.configured() || u64::from(t.edges) < t.cost(1))
            })
            && self.channels.iter().all(|c| {
                let cmp = |p: Compare| p.timer < 4 && p.h < 0x4000;
                c.conf & !0xffef == 0
                    && c.h < 0x4000
                    && c.duty <= 0x7ffff
                    && c.live <= 0x7ffff
                    && cmp(c.cmp)
                    && c.pending
                        .is_none_or(|p| cmp(p.cmp) && p.duty.is_none_or(|d| d <= 0x7ffff))
                    && c.period_duty <= 0x7ffff
                    && c.fraction < 16
                    && c.width
                        == (c.period_duty >> 4)
                            + u32::from(u32::from(c.fraction) < c.period_duty & 15)
                    && c.overflows <= 1023
                    && (c.cmp.overflow || c.overflows == 0)
                    && c.fade.as_ref().is_none_or(|f| {
                        f.timer == c.pending.map_or(c.cmp, |p| p.cmp).timer
                            && f.command & START != 0
                            && (f.steps == 0) == (f.command >> 20 & 1023 == 0)
                            && f.steps <= (f.command >> 20 & 1023)
                            && f.cycles > 0
                            && f.cycles <= Fade::cycles(f.command)
                    })
            })
            && self.running == self.run_mask()
            && self.data == self.levels()
    }
    #[cfg(test)]
    pub(in crate::chip::esp32s3) fn corrupt(&mut self) {
        self.channels[0].fraction = 16;
    }
}
