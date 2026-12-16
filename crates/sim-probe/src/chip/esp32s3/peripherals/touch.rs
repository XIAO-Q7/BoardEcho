//! Awake touch-v2 board model. Inputs are absolute oscillator counts at 500
//! charge/discharge operations. No ADC, PRNG, or host time is involved.
use crate::adapters::json::{obj, JsonValue as V};
pub(in crate::chip::esp32s3) const IRQ: u32 = 0x001401d0;
const DONE: u32 = 1 << 6;
const ACTIVE: u32 = 1 << 7;
const INACTIVE: u32 = 1 << 8;
const SCAN_DONE: u32 = 1 << 4;
const TIMEOUT: u32 = 1 << 18;
const PROX: u32 = 1 << 20;
const M: u32 = 0x3fffff;
const RTC: u64 = 0x60008000;
const SENS: u64 = RTC + 0x800;
// Offset, reset, writable bits. Strobes are decoded separately.
const CFG: [(u64, u32, u32); 9] = [
    (0x108, 0x10000100, u32::MAX),
    (0x10c, 0x000840cc, 0xfffffffc),
    (0x110, 0xf0000102, 0xffffff07),
    (0x114, 0x78000000, 0xfc3fffff),
    (0x118, 0x50000000, 0xff000000),
    (0x11c, 0x96aa8800, 0xffffff80),
    (0x124, 0x007fffff, 0x007fffff),
    (0x14c, 0, 0xfffffffc),
    (0x150, 0, 0xfffe0000),
];
pub(in crate::chip::esp32s3) fn handles(a: u64) -> bool {
    a & 3 == 0
        && matches!(a,0x60008108..=0x6000811c|0x60008124|0x6000814c|0x60008150|0x6000885c..=0x600088e0)
}

#[derive(Clone, Copy, Default, PartialEq)]
struct Sample {
    raw: u32,
    smooth: u32,
    bench: u32,
    debounce: u8,
    negative: u8,
    valid: bool,
}
#[derive(Clone, Copy, Default, PartialEq)]
struct Slot {
    count: u8,
    sum: u64,
    result: u32,
}
#[derive(Clone, Copy, PartialEq)]
struct Aperture {
    start: u64,
    n: u8,
    input: u32,
    reference: Option<(u32, u8)>,
    slope: u8,
    meas: u16,
    wait: u8,
    limit: Option<u32>,
}
impl Aperture {
    fn count(self) -> u32 {
        if self.slope == 0 {
            0
        } else {
            ((u64::from(self.input) * u64::from(self.meas) + 250) / 500).min(M.into()) as u32
        }
    }
    fn timeout(self) -> bool {
        self.limit.is_some_and(|lim| self.count() > lim)
    }
    fn duration(self) -> u64 {
        let edges = u64::from(self.wait)
            + u64::from(if self.timeout() {
                self.limit.unwrap() + 1
            } else {
                self.count().max(1)
            });
        (192 * edges - 7 * (self.start % 192) % 192).div_ceil(7)
    }
}
#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Idle,
    Wait { start: u64, phase: u32, cycles: u16 },
    Measuring(Aperture),
    TimedOut(Aperture),
}
#[derive(Clone, PartialEq)]
pub(in crate::chip::esp32s3) struct Touch {
    cfg: [u32; 9],
    conf: u32,
    threshold: [u32; 14],
    held: [u32; 15],
    sample: [Sample; 14],
    sleep_sample: Sample,
    sleep_mode: Option<u8>,
    sleep_active: bool,
    slot: [Slot; 3],
    active: u32,
    denoise: u32,
    phase: Phase,
    remaining: u32,
    current: u8,
    done: bool,
    denoise_done: bool,
    due: Option<u64>,
    visible: Option<u64>,
    force_resume: bool,
}
impl Default for Touch {
    fn default() -> Self {
        Self {
            cfg: CFG.map(|(_, v, _)| v),
            conf: 0xfff07fff,
            threshold: [0; 14],
            held: std::array::from_fn(|i| if i == 0 { 0 } else { 4096 + 32 * i as u32 }),
            sample: Default::default(),
            sleep_sample: Sample::default(),
            sleep_mode: None,
            sleep_active: false,
            slot: Default::default(),
            active: 0,
            denoise: 0,
            phase: Phase::Idle,
            remaining: 0,
            current: 0,
            done: false,
            denoise_done: false,
            due: None,
            visible: None,
            force_resume: false,
        }
    }
}
impl Touch {
    pub(in crate::chip::esp32s3) fn set(&mut self, n: usize, count: u32) -> Result<(), String> {
        if n > 14 || count > M {
            return Err("invalid touch channel or count".into());
        }
        self.held[n] = count;
        Ok(())
    }
    pub(in crate::chip::esp32s3) fn reset(&mut self) {
        *self = Self {
            held: self.held,
            ..Self::default()
        }
    }
    fn clock(&self) -> bool {
        self.cfg[1] >> 30 != 0
    }
    pub(in crate::chip::esp32s3) fn measuring(&self) -> bool {
        matches!(self.phase, Phase::Measuring(_))
    }
    pub(in crate::chip::esp32s3) fn sleep_status(&self) -> u32 {
        match self.phase {
            Phase::Idle | Phase::TimedOut(_) => 1 << 12,
            Phase::Wait { .. } => 1 << 11,
            Phase::Measuring(_) => 1 << 9,
        }
    }
    fn eligible(&self) -> bool {
        self.clock() && self.cfg[1] & (1 << 29 | 1 << 14) == 1 << 14
    }
    fn timer(&self) -> bool {
        self.cfg[1] & (1 << 16 | 1 << 13) == 1 << 13
    }
    fn mask(&self) -> u32 {
        let mask = self.normal_mask();
        self.sleep_mode.map_or(mask, |n| mask & (1 << n))
    }
    fn normal_mask(&self) -> u32 {
        (self.cfg[2] >> 10)
            & self.conf
            & if self.cfg[2] & 512 != 0 {
                0x3ffe
            } else {
                0x7ffe
            }
    }
    fn selector(&self, i: usize) -> u32 {
        self.conf >> (28 - 4 * i) & 15
    }
    fn benchmark(&self, n: usize) -> u32 {
        (0..3)
            .find(|&i| self.selector(i) == n as u32)
            .map_or(self.sample[n - 1].bench, |i| self.slot[i].result)
    }
    pub(in crate::chip::esp32s3) fn peek(&self, a: u64) -> Option<u32> {
        if a < SENS {
            return CFG
                .iter()
                .position(|&(off, _, _)| RTC + off == a)
                .map(|i| self.cfg[i]);
        }
        Some(match a - SENS {
            0x5c => self.conf | u32::from(self.done) << 19 | u32::from(self.denoise_done) << 18,
            0x60 => self.denoise,
            o @ 0x64..=0x98 => self.threshold[((o - 0x64) / 4) as usize],
            0x9c => self.active | u32::from(self.done) << 31,
            0xa0 => u32::from(self.current) << 22 | self.denoise,
            o @ 0xa4..=0xd8 => {
                let n = ((o - 0xa0) / 4) as usize;
                let s = self.sample[n - 1];
                u32::from(s.debounce) << 29
                    | match self.conf >> 16 & 3 {
                        2 => self.benchmark(n),
                        3 => s.smooth,
                        _ => s.raw,
                    }
            }
            0xdc => u32::from(self.sleep_sample.debounce) << 29 | self.sleep_sample.bench,
            0xe0 => self
                .slot
                .iter()
                .fold(0, |v, s| (v << 8) | u32::from(s.count)),
            _ => return None,
        })
    }
    pub(in crate::chip::esp32s3) fn enter_sleep(
        &mut self,
        t: u64,
        slow: u32,
        power_down: bool,
    ) -> Result<(), &'static str> {
        let n = (self.cfg[3] >> 27) as u8;
        if n == 15 && !power_down {
            return Ok(());
        }
        if !(1..=14).contains(&n) || self.cfg[3] & (1 << 26) != 0 || self.cfg[2] & (1 << 9) != 0 {
            return Err("unsupported sleep touch channel, proximity or shield mode");
        }
        self.cancel();
        self.sleep_mode = Some(n);
        self.sleep_active = false;
        if self.eligible() && self.timer() && self.mask() != 0 {
            self.next(t, slow, false);
        }
        Ok(())
    }
    pub(in crate::chip::esp32s3) fn leave_sleep(&mut self, t: u64, slow: u32) {
        if self.sleep_mode.take().is_some() {
            self.cancel();
            if self.eligible() && self.timer() && self.mask() != 0 {
                self.next(t, slow, false);
            }
        }
    }
    fn cancel(&mut self) {
        self.phase = Phase::Idle;
        self.due = None;
        self.visible = None;
        self.remaining = 0;
        self.force_resume = false
    }
    fn busy(&mut self, n: u8) {
        self.current = n;
        self.done = false;
        self.denoise_done = false;
        self.visible = None
    }
    fn start(&mut self, t: u64, delayed: bool) {
        let n = self.remaining.trailing_zeros() as u8;
        let shift = 29 - 3 * (n % 10);
        let a = Aperture {
            start: t,
            n,
            input: self.held[n as usize],
            reference: (self.cfg[2] & 4 != 0).then(|| (self.held[0], (self.cfg[2] & 3) as u8)),
            slope: (self.cfg[7 + usize::from(n >= 10)] >> shift & 7) as u8,
            meas: (self.cfg[0] >> 16) as u16,
            wait: (self.cfg[1] >> 17) as u8,
            limit: (self.cfg[6] & (1 << 22) != 0).then_some(self.cfg[6] & M),
        };
        self.phase = Phase::Measuring(a);
        self.due = Some(t + a.duration());
        if delayed {
            self.visible = Some(t + 1)
        } else {
            self.busy(n)
        }
    }
    fn next(&mut self, t: u64, slow: u32, success: bool) {
        #[cfg(test)]
        crate::chip::esp32s3::p8_idle_controls::work(78);
        if self.remaining == 0 && (!self.timer() || self.mask() == 0) {
            self.cancel();
            return;
        }
        let div = if self.active != 0 {
            1 << (self.cfg[1] >> 25 & 3)
        } else {
            1
        };
        let cycles = (self.cfg[0] & 65535).div_ceil(div) as u16;
        if cycles == 0 {
            if self.remaining == 0 {
                self.remaining = self.mask()
            }
            self.start(t, success)
        } else {
            self.phase = Phase::Wait {
                start: t,
                phase: slow,
                cycles,
            };
            self.visible = None;
            self.due = Some(t + (60000 * u64::from(cycles) - u64::from(slow)).div_ceil(17))
        }
    }
    pub(in crate::chip::esp32s3) fn deadline(&self) -> Option<u64> {
        self.visible.or(self.due)
    }
    pub(in crate::chip::esp32s3) fn edge(&mut self, t: u64, slow: u32) -> u32 {
        match self.phase {
            Phase::Wait { .. } => {
                if self.remaining == 0 {
                    self.remaining = self.mask()
                }
                self.start(t, false);
                0
            }
            Phase::Measuring(a) if self.visible == Some(t) => {
                self.busy(a.n);
                0
            }
            Phase::Measuring(a) => {
                self.busy(a.n);
                if a.timeout() {
                    self.phase = Phase::TimedOut(a);
                    self.due = None;
                    return TIMEOUT;
                }
                #[cfg(test)]
                crate::chip::esp32s3::p8_idle_controls::work(76);
                self.done = true;
                self.denoise_done = a.reference.is_some();
                let mut x = a.count();
                if let Some((r, grade)) = a.reference {
                    self.denoise = r;
                    x = x.saturating_sub(r & ((1 << [12, 10, 8, 4][grade as usize]) - 1))
                }
                let mut events = DONE | self.publish(a.n as usize, x);
                self.remaining &= !(1 << a.n);
                if self.remaining == 0 {
                    events |= SCAN_DONE
                }
                self.next(t, slow, true);
                events
            }
            _ => unreachable!("touch edge without deadline"),
        }
    }
    fn publish(&mut self, n: usize, x: u32) -> u32 {
        if self.sleep_mode.is_some() {
            return Self::filter(
                &mut self.sleep_sample,
                &mut self.sleep_active,
                x,
                self.cfg[3] & M,
                self.cfg[5],
                false,
            );
        }
        let mut prox = false;
        let mut irq = 0;
        let len = (self.cfg[4] >> 24) as u8;
        for i in 0..3 {
            if self.selector(i) == n as u32 {
                prox = true;
                if len != 0 {
                    let s = &mut self.slot[i];
                    if s.count == len {
                        s.count = 0;
                        s.sum = 0
                    }
                    s.count += 1;
                    s.sum += u64::from(x);
                    if s.count == len {
                        s.result = s.sum.min(M.into()) as u32;
                        irq |= PROX
                    }
                }
            }
        }
        let mut active = self.active & (1 << n) != 0;
        irq |= Self::filter(
            &mut self.sample[n - 1],
            &mut active,
            x,
            self.threshold[n - 1],
            self.cfg[5],
            prox,
        );
        self.active = (self.active & !(1 << n)) | (u32::from(active) << n);
        irq
    }
    fn filter(s: &mut Sample, state: &mut bool, x: u32, threshold: u32, f: u32, prox: bool) -> u32 {
        let mut irq = 0;
        if !s.valid {
            *s = Sample {
                raw: x,
                smooth: x,
                bench: x,
                valid: true,
                ..Sample::default()
            };
            return irq;
        }
        s.raw = x;
        if f >> 31 == 0 {
            s.smooth = x;
            return irq;
        }
        let iir =
            |v: u32, x: u32, k: u64| ((u64::from(v) * (k - 1) + u64::from(x) + k / 2) / k) as u32;
        s.smooth = iir(s.smooth, x, 1 << (f >> 9 & 3));
        let delta = i64::from(s.smooth) - i64::from(s.bench);
        let th = i64::from(threshold);
        let h = i64::from(f >> 23 & 3);
        let active = *state;
        let change = !prox
            && th != 0x1fffff
            && if active {
                delta < th - h || h == 0 && delta == th
            } else {
                delta > th + h
            };
        if change {
            s.negative = 0;
            s.debounce += 1;
            if u32::from(s.debounce) > (f >> 25 & 7) {
                s.debounce = 0;
                *state = !active;
                irq |= if active { INACTIVE } else { ACTIVE }
            }
        } else {
            s.debounce = 0;
            let band = |shift: u32| th * [4, 3, 2, 8][((f >> shift) & 3) as usize] / 8;
            if !active && delta < -band(19) && f & 128 == 0 {
                s.negative += 1;
                if u32::from(s.negative) > (f >> 15 & 15) {
                    s.bench = s.smooth;
                    s.negative = 0
                }
            } else {
                s.negative = 0;
                if !active && (delta <= band(21) || f & 256 != 0) {
                    let mode = f >> 28 & 7;
                    s.bench = if mode == 7 {
                        let step = i64::from(f >> 11 & 15);
                        (i64::from(s.bench) + delta.clamp(-step, step)) as u32
                    } else {
                        iir(s.bench, s.smooth, 4 << mode)
                    };
                }
            }
        }
        irq
    }
    fn clear_history(&mut self) {
        self.cancel();
        self.sample = Default::default();
        self.slot = Default::default();
        self.active = 0;
        self.denoise = 0;
        self.busy(0)
    }
    pub(in crate::chip::esp32s3) fn write(&mut self, a: u64, v: u32, t: u64, slow: u32) -> bool {
        let old = self.cfg[1];
        let mask = self.mask();
        if a < SENS {
            let Some(i) = CFG.iter().position(|&(off, _, _)| RTC + off == a) else {
                return false;
            };
            let rw = CFG[i].2;
            if v & !(rw | if i == 4 { 1 << 23 } else { 0 }) != 0 {
                return false;
            }
            if i == 4 && v & (1 << 23) != 0 {
                self.sleep_sample = Default::default();
                self.sleep_active = false;
            }
            if i == 4 && (self.cfg[i] ^ v) & rw != 0 {
                self.slot = Default::default()
            }
            if i == 5 && self.cfg[i] != v {
                for s in &mut self.sample {
                    s.debounce = 0;
                    s.negative = 0
                }
            }
            self.cfg[i] = v & rw;
        } else {
            match a - SENS {
                0x5c => {
                    for i in 0..3 {
                        let n = v >> (28 - 4 * i) & 15;
                        if n != self.selector(i) {
                            self.slot[i] = Slot::default();
                            if (1..15).contains(&n) {
                                self.active &= !(1 << n);
                                self.sample[n as usize - 1].debounce = 0
                            }
                        }
                    }
                    self.conf = v & 0xfff37fff;
                    if v & (1 << 15) != 0 {
                        self.active = 0;
                        for s in &mut self.sample {
                            s.debounce = 0
                        }
                    }
                }
                o @ 0x64..=0x98 if v <= M => {
                    let i = ((o - 0x64) / 4) as usize;
                    if self.threshold[i] != v {
                        self.threshold[i] = v;
                        self.sample[i].debounce = 0;
                        self.sample[i].negative = 0
                    }
                }
                0x9c if v & (1 << 30) == 0 => {
                    if self.clock() {
                        let clr = v >> 15 & 0x7fff;
                        for n in 1..15 {
                            if clr & (1 << n) != 0 {
                                self.sample[n - 1] = Sample {
                                    raw: M,
                                    bench: M,
                                    ..Default::default()
                                }
                            }
                        }
                        for i in 0..3 {
                            if clr & (1 << self.selector(i)) != 0 {
                                self.slot[i] = Slot::default()
                            }
                        }
                        if clr & 1 != 0 {
                            self.denoise = 0;
                            self.denoise_done = false
                        }
                        self.active &= !clr;
                    }
                }
                _ => return false,
            }
        }
        if !matches!(a, 0x6000810c | 0x60008110 | 0x6000885c) {
            return true;
        }
        let ctrl = self.cfg[1];
        if ctrl & (1 << 29) != 0 {
            self.clear_history();
            return true;
        }
        let removed = mask & !self.mask();
        for n in 1..15 {
            if removed & (1 << n) != 0 {
                self.sample[n - 1].debounce = 0;
                self.sample[n - 1].negative = 0
            }
        }
        self.active &= !removed;
        for i in 0..3 {
            if removed & (1 << self.selector(i)) != 0 {
                self.slot[i].count = 0;
                self.slot[i].sum = 0
            }
        }
        self.remaining &= !removed;
        if !self.eligible()
            || self.mask() == 0
            || (old ^ ctrl) & (1 << 16) != 0
            || ctrl & (1 << 16) == 0 && !self.timer()
        {
            // Software-triggered sweeps retain windows between triggers.
            // Explicitly stopping the timer, switching modes, or losing
            // power discards an unfinished sum but not the published result.
            if (old ^ ctrl) & (1 << 13 | 1 << 14 | 1 << 16 | 3 << 30) != 0 {
                let target = (self.cfg[4] >> 24) as u8;
                for slot in &mut self.slot {
                    if slot.count < target {
                        slot.count = 0;
                        slot.sum = 0;
                    }
                }
            }
            self.cancel()
        }
        if !self.eligible() || self.mask() == 0 {
            return true;
        }
        let in_flight = match self.phase {
            Phase::Measuring(a) | Phase::TimedOut(a) => Some(a.n),
            _ => None,
        };
        let force = ctrl >> 27 & 3;
        if force == 3 {
            if let Some(n) = in_flight {
                self.remaining &= !(1 << n);
                self.due = None;
                self.visible = None;
                self.phase = Phase::Idle;
                self.force_resume = true
            }
            return true;
        }
        if self.force_resume {
            if force == 0 {
                self.force_resume = false;
                self.next(t, slow, false)
            }
            return true;
        }
        if in_flight.is_some_and(|n| removed & (1 << n) != 0) {
            if self.remaining != 0 {
                self.start(t, false);
                return true;
            }
            self.cancel()
        }
        if matches!(self.phase, Phase::Wait { .. }) && self.remaining == 0 && !self.timer() {
            self.cancel()
        }
        if self.phase == Phase::Idle
            && (self.timer()
                || ctrl & (1 << 16) != 0 && old & (1 << 15) == 0 && ctrl & (1 << 15) != 0)
        {
            self.remaining = self.mask();
            self.start(t, false)
        }
        true
    }
    pub(in crate::chip::esp32s3) fn valid(&self, now: u64, rtc_phase: u64) -> bool {
        let mask = self.mask();
        if self.cfg.iter().zip(CFG).any(|(v, (_, _, rw))| v & !rw != 0)
            || self.conf & !0xfff37fff != 0
            || self.held.iter().chain(&self.threshold).any(|&v| v > M)
            || self.current > 14
            || self
                .sleep_mode
                .is_some_and(|n| !(1..=14).contains(&n) || self.cfg[3] >> 27 != u32::from(n))
            || self.sleep_sample.bench > M
            || self.sleep_sample.smooth > M
            || self.sleep_sample.raw > M
            || self.sleep_sample.debounce > 7
            || self.active & !self.normal_mask() != 0
            || self.remaining & !mask != 0
            || self.denoise > M
            || self.denoise_done && !self.done
            || self.done && self.current == 0
        {
            return false;
        }
        let len = (self.cfg[4] >> 24) as u8;
        for (i, s) in self.slot.iter().enumerate() {
            let n = self.selector(i);
            if s.count > len
                || s.sum > u64::from(s.count) * u64::from(M)
                || s.result > M
                || ((n == 0 || n == 15 || len == 0) && *s != Slot::default())
                || self.normal_mask() & (1 << n) == 0 && s.count != 0
                || s.count != 0 && s.count == len && s.result != s.sum.min(M.into()) as u32
            {
                return false;
            }
        }
        for (i, s) in self.sample.iter().enumerate() {
            if s.raw > M
                || s.smooth > M
                || s.bench > M
                || u32::from(s.debounce) > self.cfg[5] >> 25 & 7
                || u32::from(s.negative) > self.cfg[5] >> 15 & 15
                || !s.valid
                    && !(s.smooth == 0
                        && s.raw == s.bench
                        && matches!(s.raw, 0 | M)
                        && s.debounce == 0
                        && s.negative == 0
                        && self.active & (2 << i) == 0)
                || (self.normal_mask() & (2 << i) == 0 || self.cfg[5] >> 31 == 0)
                    && (s.debounce != 0 || s.negative != 0)
            {
                return false;
            }
        }
        let armed = self.eligible() && mask != 0 && (self.timer() || self.cfg[1] & (1 << 16) != 0);
        let force = self.cfg[1] >> 27 & 3;
        match self.phase {
            Phase::Idle => {
                self.due.is_none()
                    && self.visible.is_none()
                    && if self.force_resume {
                        armed && force != 0
                    } else {
                        self.remaining == 0 && !(armed && self.timer() && force != 3)
                    }
            }
            Phase::Wait {
                start,
                phase,
                cycles,
            } => {
                armed
                    && !self.force_resume
                    && (self.remaining != 0 || self.timer())
                    && cycles != 0
                    && phase < 60000
                    && start <= now
                    && (u64::from(phase) + 17 * ((now - start) % 60000)) % 60000 == rtc_phase
                    && self.visible.is_none()
                    && self.due.is_some_and(|d| {
                        d > now
                            && start.checked_add(
                                (60000 * u64::from(cycles) - u64::from(phase)).div_ceil(17),
                            ) == Some(d)
                    })
            }
            Phase::Measuring(a) | Phase::TimedOut(a) => {
                if !armed
                    || self.force_resume
                    || !(1..15).contains(&a.n)
                    || self.remaining.trailing_zeros() != u32::from(a.n)
                    || a.start > now
                    || a.input > M
                    || a.slope > 7
                    || a.reference.is_some_and(|(r, g)| r > M || g > 3)
                    || a.limit.is_some_and(|l| l > M)
                {
                    return false;
                }
                let end = a.start.checked_add(a.duration());
                if matches!(self.phase, Phase::TimedOut(_)) {
                    a.timeout()
                        && end.is_some_and(|d| d <= now)
                        && self.visible.is_none()
                        && self.due.is_none()
                        && !self.done
                        && self.current == a.n
                } else {
                    end == self.due
                        && self.due.is_some_and(|d| d > now)
                        && if let Some(v) = self.visible {
                            a.start == now && v == now + 1 && self.done
                        } else {
                            self.current == a.n && !self.done
                        }
                }
            }
        }
    }
    pub(in crate::chip::esp32s3) fn state(&self, now: u64, raw: u32, ena: u32) -> V {
        let u = |n: u32| V::Uint(n.into());
        let guard = self.cfg[2] >> 28;
        obj([
            (
                "phase",
                V::String(
                    match self.phase {
                        Phase::Idle => "idle",
                        Phase::Wait { .. } => "wait",
                        Phase::Measuring(_) => "measuring",
                        Phase::TimedOut(_) => "timed_out",
                    }
                    .into(),
                ),
            ),
            ("current_channel", u(self.current.into())),
            ("scan_mask", u(self.mask())),
            ("active_mask", u(self.active)),
            ("denoise", u(self.denoise)),
            ("guard", u(guard)),
            (
                "guard_active",
                V::Bool(
                    self.cfg[2] & 512 != 0
                        && (1..14).contains(&guard)
                        && self.active & (1 << guard) != 0,
                ),
            ),
            ("shield", V::Bool(self.cfg[2] & 512 != 0)),
            ("raw", u(raw & IRQ)),
            ("ena", u(ena & IRQ)),
            ("st", u(raw & ena & IRQ)),
            (
                "remaining_quanta",
                self.deadline().map_or(V::Null, |d| V::Uint(d - now)),
            ),
            ("held", V::Array(self.held.map(u).to_vec())),
            (
                "channels",
                V::Array(
                    self.sample
                        .iter()
                        .enumerate()
                        .map(|(i, s)| {
                            obj([
                                ("channel", u(i as u32 + 1)),
                                ("raw", u(s.raw)),
                                ("smooth", u(s.smooth)),
                                ("benchmark", u(self.benchmark(i + 1))),
                                ("debounce", u(s.debounce.into())),
                                ("valid", V::Bool(s.valid)),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "slots",
                V::Array(
                    self.slot
                        .iter()
                        .enumerate()
                        .map(|(i, s)| {
                            obj([
                                ("channel", u(self.selector(i))),
                                ("count", u(s.count.into())),
                                ("result", u(s.result)),
                            ])
                        })
                        .collect(),
                ),
            ),
        ])
    }
    #[cfg(test)]
    pub(in crate::chip::esp32s3) fn corrupt(&mut self, k: usize) {
        match k {
            0 => self.current = 15,
            1 => self.held[2] = M + 1,
            2 => self.cfg[1] |= 1,
            3 => self.remaining |= 1,
            4 => self.due = Some(0),
            5 => self.due = self.due.map(|v| v + 1),
            6 => self.sample[2].raw = 7,
            7 => self.sample[0].debounce = 8,
            8 => self.slot[0].sum = u64::MAX,
            9 => self.slot[1].result = 1,
            10 => self.active |= 1,
            11 => self.visible = Some(0),
            12 => {
                if let Phase::Measuring(a) = &mut self.phase {
                    a.wait ^= 128
                }
            }
            _ => unreachable!(),
        }
    }
}
