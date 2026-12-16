const MASK: u64 = (1u64 << 52) - 1;
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Default)]
struct Counter {
    value: u64,
    staged: u64,
    latched: u64,
    valid: bool,
}
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Default)]
struct Alarm {
    staged: u64,
    cfg: u32,
    next: u64,
    armed: bool,
    period: u32,
}
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone)]
pub(in crate::chip::esp32s3) struct Timer {
    conf: u32,
    counter: [Counter; 2],
    alarm: [Alarm; 3],
    raw: u32,
    enable: u32,
}
impl Default for Timer {
    fn default() -> Self {
        Self {
            conf: 0x46000000,
            counter: Default::default(),
            alarm: Default::default(),
            raw: 0,
            enable: 0,
        }
    }
}
fn half(v: u64, lo: bool) -> u32 {
    if lo {
        v as u32
    } else {
        (v >> 32) as u32
    }
}
fn set_half(v: &mut u64, lo: bool, x: u32) {
    *v = if lo {
        (*v & !0xffffffff) | u64::from(x)
    } else {
        (*v & 0xffffffff) | (u64::from(x & 0xfffff) << 32)
    }
}
impl Timer {
    pub(in crate::chip::esp32s3) fn sources(&self) -> u32 {
        self.raw & self.enable
    }
    fn counts(&self, u: usize, stalled: [bool; 2]) -> bool {
        self.conf & (1 << (30 - u)) != 0
            && !(0..2).any(|c| stalled[c] && self.conf & (1 << (28 - 2 * u - c)) != 0)
    }
    fn distance(now: u64, next: u64) -> u64 {
        // TRM table 11.4-2: a target already passed in the same half
        // of the 52-bit range does not wait a full counter revolution.
        if now >= next && now - next < (1 << 51) - 1 && (now ^ next) >> 51 == 0 {
            1
        } else {
            ((next.wrapping_sub(now).wrapping_sub(1)) & MASK) + 1
        }
    }
    pub(in crate::chip::esp32s3) fn next(&self, stalled: [bool; 2]) -> Option<u64> {
        self.alarm
            .iter()
            .enumerate()
            .filter_map(|(a, t)| {
                let u = (t.cfg >> 31) as usize;
                (t.armed && self.conf & (1 << (24 - a)) != 0 && self.counts(u, stalled))
                    .then(|| Self::distance(self.counter[u].value, t.next))
            })
            .min()
    }
    pub(in crate::chip::esp32s3) fn advance(&mut self, n: u64, stalled: [bool; 2]) {
        for u in 0..2 {
            if !self.counts(u, stalled) {
                continue;
            }
            let now = self.counter[u].value;
            self.counter[u].value = (now + n) & MASK;
            for (a, t) in self.alarm.iter_mut().enumerate() {
                if !t.armed || t.cfg >> 31 != u as u32 || self.conf & (1 << (24 - a)) == 0 {
                    continue;
                }
                let d = Self::distance(now, t.next);
                if n >= d {
                    self.raw |= 1 << a;
                    if t.cfg & (1 << 30) != 0 && t.period != 0 {
                        let period = u64::from(t.period);
                        let elapsed = self.counter[u].value.wrapping_sub(t.next) & MASK;
                        t.next = (self.counter[u].value + period - elapsed % period) & MASK
                    } else {
                        t.armed = false
                    }
                }
            }
        }
    }
    fn load_alarm(&mut self, a: usize) {
        let t = &mut self.alarm[a];
        let now = self.counter[(t.cfg >> 31) as usize].value;
        t.period = t.cfg & 0x03ffffff;
        t.next = if t.cfg & (1 << 30) != 0 {
            (now + u64::from(t.period)) & MASK
        } else {
            t.staged
        };
        t.armed = true;
    }
    pub(in crate::chip::esp32s3) fn read(&self, off: usize) -> Option<u32> {
        Some(match off {
            0 => self.conf,
            4 | 8 => u32::from(self.counter[off / 4 - 1].valid) << 29,
            0xc..=0x18 => half(self.counter[(off - 0xc) / 8].staged, (off - 0xc) % 8 == 4),
            0x1c..=0x30 => half(self.alarm[(off - 0x1c) / 8].staged, (off - 0x1c) % 8 == 4),
            0x34..=0x3c => self.alarm[(off - 0x34) / 4].cfg,
            0x40..=0x4c => half(
                self.counter[(off - 0x40) / 8].latched,
                (off - 0x40) % 8 == 4,
            ),
            0x50..=0x60 | 0x6c => 0,
            0x64 => self.enable,
            0x68 => self.raw,
            0x70 => self.raw & self.enable,
            0x74..=0x88 => half(
                self.alarm[(off - 0x74) / 8].next,
                (off - 0x74).is_multiple_of(8),
            ),
            _ => return None,
        })
    }
    pub(in crate::chip::esp32s3) fn write(&mut self, off: usize, v: u32) -> bool {
        match off {
            0 => self.conf = v & 0xffc00001,
            4 | 8 => {
                let c = &mut self.counter[off / 4 - 1];
                if v & (1 << 29) != 0 {
                    c.valid = false
                }
                if v & (1 << 30) != 0 {
                    c.latched = c.value;
                    c.valid = true
                }
            }
            0xc..=0x18 => set_half(
                &mut self.counter[(off - 0xc) / 8].staged,
                (off - 0xc) % 8 == 4,
                v,
            ),
            0x1c..=0x30 => set_half(
                &mut self.alarm[(off - 0x1c) / 8].staged,
                (off - 0x1c) % 8 == 4,
                v,
            ),
            0x34..=0x3c => {
                let t = &mut self.alarm[(off - 0x34) / 4];
                if (t.cfg ^ v) & (1 << 30) != 0 {
                    t.next = if v & (1 << 30) != 0 {
                        // COMP_LOAD synchronizes the period even in target mode.
                        // Starting period mode uses it even if the old one-shot fired.
                        t.armed = t.period != 0;
                        (self.counter[(v >> 31) as usize].value + u64::from(t.period)) & MASK
                    } else {
                        t.staged
                    };
                }
                t.cfg = v & 0xc3ffffff;
            }
            0x50..=0x58 => {
                if v & 1 != 0 {
                    self.load_alarm((off - 0x50) / 4)
                }
            }
            0x5c | 0x60 => {
                if v & 1 != 0 {
                    let c = &mut self.counter[(off - 0x5c) / 4];
                    c.value = c.staged
                }
            }
            0x64 => self.enable = v & 7,
            0x6c => self.raw &= !(v & 7),
            _ => return false,
        };
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idf_load_before_period_mode_fires_on_both_ten_ms_edges() {
        let mut t = Timer::default();
        let stalls = [false, true];
        assert!(t.write(0x34, 1 << 31 | 160_000));
        assert!(t.write(0x50, 1));
        assert!(t.write(0, 1 << 24));
        assert!(t.write(0x34, 3 << 30 | 160_000));
        assert!(t.write(0x64, 1));
        assert!(t.write(0, 1 << 29 | 1 << 26 | 1 << 24));
        for _ in 0..2 {
            assert_eq!(t.next(stalls), Some(160_000));
            t.advance(159_999, stalls);
            assert_eq!(t.sources(), 0);
            t.advance(1, stalls);
            assert_eq!(t.sources(), 1);
            assert!(t.write(0x6c, 1));
        }
    }
}
