//! Timer group watchdog and TG0 crystal-edge clock measurement.
use super::wdt::Wdt;
pub(in crate::chip::esp32s3) const BASE: u64 = 0x6001f000;
// Each timer is a 54-bit up/down counter with a software snapshot latch.
const MASK: u64 = (1 << 54) - 1;
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone)]
struct Counter {
    cfg: u32,
    count: u64,
    snapshot: u64,
    alarm: u64,
    load: u64,
    phase48: u64,
}
impl Default for Counter {
    fn default() -> Self {
        Self {
            cfg: 0x60002000,
            count: 0,
            snapshot: 0,
            alarm: 0,
            load: 0,
            phase48: 0,
        }
    }
}
impl Counter {
    fn period(&self) -> u64 {
        48 * match (self.cfg >> 13) & 65535 {
            0 => 65536,
            1 => 2,
            n => u64::from(n),
        }
    }
    fn until_alarm(&self) -> Option<u64> {
        if self.cfg & 0x80000400 != 0x80000400 {
            return None;
        }
        let d = if self.cfg & (1 << 30) != 0 {
            self.alarm.wrapping_sub(self.count)
        } else {
            self.count.wrapping_sub(self.alarm)
        } & MASK;
        // TRM tables 12.2-1/2: in either direction, a distance over
        // half the counter range denotes an already-passed threshold.
        Some(if d > 1 << 53 { 1 } else { d.max(1) })
    }
    fn tick(&mut self, q: u64, apb48: u64) -> bool {
        if self.cfg >> 31 == 0 {
            return false;
        }
        self.phase48 += if self.cfg & 512 != 0 { 4 * q } else { apb48 };
        let period = self.period();
        let mut ticks = self.phase48 / period;
        self.phase48 %= period;
        let hit = self.until_alarm().filter(|d| *d <= ticks);
        if let Some(d) = hit {
            self.cfg &= !1024;
            if self.cfg & (1 << 29) != 0 {
                self.count = self.load;
                ticks -= d;
            }
        }
        self.count = if self.cfg & (1 << 30) != 0 {
            self.count.wrapping_add(ticks)
        } else {
            self.count.wrapping_sub(ticks)
        } & MASK;
        hit.is_some()
    }
    fn read(&self, off: u64) -> u32 {
        match off {
            0 => self.cfg,
            4 => self.snapshot as u32,
            8 => (self.snapshot >> 32) as u32,
            16 => self.alarm as u32,
            20 => (self.alarm >> 32) as u32,
            24 => self.load as u32,
            28 => (self.load >> 32) as u32,
            _ => 0,
        }
    }
    fn write(&mut self, off: u64, v: u32) -> bool {
        match off {
            0 => {
                if v & 4096 != 0 || (v ^ self.cfg) & 0x1fffe200 != 0 {
                    self.phase48 = 0;
                }
                self.cfg = v & 0xffffe600;
            }
            12 => {
                if v >> 31 != 0 {
                    self.snapshot = self.count;
                }
            }
            16 | 20 | 24 | 28 => {
                let r = if off < 24 {
                    &mut self.alarm
                } else {
                    &mut self.load
                };
                if off & 4 == 0 {
                    *r = (*r & !0xffffffff) | u64::from(v);
                } else {
                    *r = (*r as u32 as u64) | ((u64::from(v) << 32) & MASK);
                }
            }
            32 => self.count = self.load,
            _ => return false,
        }
        true
    }
}
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone)]
pub(in crate::chip::esp32s3) struct Group {
    id: usize,
    timers: [Counter; 2],
    pub(in crate::chip::esp32s3) wdt: Wdt,
    pub(in crate::chip::esp32s3) apb_phase: u64,
    raw: u32,
    ena: u32,
    cfg: u32,
    timeout: u32,
    value: u32,
    measuring: bool,
    age: u64,
    samples: u64,
}
impl Group {
    pub(in crate::chip::esp32s3) fn new(id: usize) -> Self {
        Self {
            id,
            timers: Default::default(),
            wdt: Wdt::main(id == 0),
            apb_phase: 0,
            raw: 0,
            ena: 0,
            cfg: 0x13000,
            timeout: 0xffffff98,
            value: 0,
            measuring: id == 0,
            age: 0,
            samples: 0,
        }
    }
    pub(in crate::chip::esp32s3) fn irq(&self) -> u32 {
        self.raw & self.ena
    }
    pub(in crate::chip::esp32s3) fn alarm_remaining(&self, apb: u64, q: u64) -> Option<u64> {
        self.timers
            .iter()
            .filter_map(|t| {
                let edges = t
                    .until_alarm()?
                    .saturating_mul(t.period())
                    .saturating_sub(t.phase48);
                Some(edges.div_ceil(if t.cfg & 512 != 0 { 4 * q } else { apb }))
            })
            .min()
    }
    pub(in crate::chip::esp32s3) fn read(&self, off: u64) -> Option<u32> {
        Some(match off {
            0..=0x44 => self.timers[(off / 0x24) as usize].read(off % 0x24),
            0x48..=0x64 => self.wdt.read((off as usize - 0x48) / 4)?,
            0x68 if self.id == 0 => self.cfg,
            0x6c if self.id == 0 => self.value,
            0x80 if self.id == 0 => self.timeout,
            0x70 => self.ena,
            0x74 => self.raw,
            0x78 => self.raw & self.ena,
            0x7c => 0,
            _ => return None,
        })
    }
    pub(in crate::chip::esp32s3) fn write(&mut self, off: u64, v: u32) -> bool {
        match off {
            0..=0x44 => return self.timers[(off / 0x24) as usize].write(off % 0x24, v),
            0x48..=0x64 => return self.wdt.write((off as usize - 0x48) / 4, v),
            0x68 if self.id == 0 => {
                let start = v & !self.cfg & 0x80001000 != 0;
                self.cfg = (v & 0xffff7000) | (self.cfg & 0x8000);
                if v & 0x80001000 == 0 {
                    self.measuring = false
                }
                if start {
                    self.measuring = true;
                    self.cfg &= !0x8000;
                    self.timeout &= !1;
                    self.age = 0;
                    self.samples = 0;
                }
            }
            0x80 if self.id == 0 => self.timeout = (v & !7) | (self.timeout & 1),
            0x70 => self.ena = v & 7,
            0x7c => self.raw &= !v,
            _ => return false,
        }
        true
    }
    fn sample_rate(&self, clk: u32) -> u64 {
        match self.cfg >> 13 & 3 {
            0 => 136000 * 256,
            1 if clk & (1 << 9) != 0 && clk & 0xc0 == 0 => 17500000,
            _ => 0,
        }
    }
    pub(in crate::chip::esp32s3) fn cal_remaining(&self, clk: u32) -> Option<u64> {
        if !self.measuring {
            return None;
        }
        let rate = self.sample_rate(clk);
        let goal = u64::from((self.cfg >> 16) & 0x7fff).max(1) * 480000000 * 256;
        let limit = u64::from(self.timeout >> 7) * 12;
        (rate != 0)
            .then(|| goal.saturating_sub(self.samples).div_ceil(rate).max(1))
            .into_iter()
            .chain((limit != 0).then(|| limit.saturating_sub(self.age).max(1)))
            .min()
    }
    pub(in crate::chip::esp32s3) fn tick(
        &mut self,
        q: u64,
        apb48: u64,
        clk: u32,
    ) -> Option<crate::chip::esp32s3::reset::Reset> {
        for (i, t) in self.timers.iter_mut().enumerate() {
            if t.tick(q, apb48) {
                self.raw |= 1 << i;
            }
        }
        self.apb_phase += apb48;
        let edges = self.apb_phase / 48;
        self.apb_phase %= 48;
        let reset = match self.wdt.tick(edges) {
            Some(1) => {
                self.raw |= 4;
                None
            }
            Some(a @ 2..) => self.wdt.reset_action(a, self.id),
            _ => None,
        };
        if self.measuring {
            let rate = self.sample_rate(clk);
            self.age += q;
            self.samples += rate * q;
            if self.samples >= u64::from((self.cfg >> 16) & 0x7fff).max(1) * 480000000 * 256 {
                self.value = ((self.age / 12) as u32) << 7 | ((self.cfg >> 12) & 1);
                self.cfg |= 1 << 15;
                if self.cfg & 0x1000 != 0 {
                    self.age = 0;
                    self.samples -= u64::from((self.cfg >> 16) & 0x7fff).max(1) * 480000000 * 256;
                } else {
                    self.measuring = false
                }
            } else if self.timeout >> 7 != 0 && self.age / 12 >= u64::from(self.timeout >> 7) {
                self.timeout |= 1;
                self.measuring = false
            }
        }
        reset
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn calibration_measures_xtal_and_times_out_without_source() {
        let mut g = Group::new(0);
        assert!(g.write(0x68, 0));
        assert!(g.write(0x80, 100_000 << 7));
        assert!(g.write(0x68, 1 << 31 | 17 << 16));
        assert_eq!(g.cal_remaining(0), Some(60000));
        assert_eq!(g.tick(59999, 0, 0), None);
        assert_eq!(g.cfg & 0x8000, 0);
        assert_eq!(g.tick(1, 0, 0), None);
        assert_eq!(g.read(0x6c), Some(5000 << 7));
        assert!(g.write(0x68, 0));
        assert!(g.write(0x80, 77 << 7));
        assert!(g.write(0x68, 1 << 31 | 17 << 16 | 2 << 13));
        assert_eq!(g.tick(924, 0, 0), None);
        assert_eq!(g.timeout & 1, 1);
        assert_eq!(g.cfg & 0x8000, 0);
    }
}
