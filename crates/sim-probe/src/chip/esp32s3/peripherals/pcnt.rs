//! Pulse counter. Count/watch decisions use one image of all four qualified
//! lines. A raw IRQ episode and the last readable event report have distinct
//! lifetimes: the stock ISR clears the former before reading the latter.
pub(in crate::chip::esp32s3) const BASE: u64 = 0x6001_7000;
#[derive(Clone, Copy, PartialEq, Default)]
struct Line {
    raw: Option<bool>,
    accepted: Option<bool>,
    remaining: u64,
}
#[derive(Clone, PartialEq)]
struct Unit {
    conf: [u32; 3],
    effective: [u32; 2],
    count: i16,
    report: u8,
    lines: [Line; 4],
}
impl Default for Unit {
    fn default() -> Self {
        Self {
            conf: [0x3c10, 0, 0],
            effective: [0; 2],
            count: 0,
            report: 0,
            lines: Default::default(),
        }
    }
}
impl Unit {
    fn clear(&mut self) {
        self.count = 0;
        self.effective.copy_from_slice(&self.conf[1..]);
    }
    fn listening(&self) -> bool {
        [16, 18, 24, 26]
            .into_iter()
            .any(|shift| matches!(self.conf[0] >> shift & 3, 1 | 2))
    }
    fn threshold(&self) -> u64 {
        if self.conf[0] & 1024 == 0 {
            0
        } else {
            u64::from(self.conf[0] & 1023)
        }
    }
    fn accepted(&self) -> [Option<bool>; 4] {
        self.lines.map(|l| l.accepted)
    }
    fn sample(&mut self, raw: [Option<bool>; 4], period: u64) {
        let duration = self.threshold() * period;
        for (l, value) in self.lines.iter_mut().zip(raw) {
            l.raw = value;
            if value.is_none() || l.accepted.is_none() || duration == 0 {
                l.accepted = value;
            }
            if value == l.accepted {
                l.remaining = 0;
            } else if l.remaining == 0 {
                l.remaining = duration;
            }
        }
    }
    fn add(&mut self, old: [Option<bool>; 4], pending: bool) -> bool {
        let new = self.accepted();
        let mut delta = 0;
        for i in 0..2 {
            let (Some(a), Some(b), Some(ctrl)) = (old[i], new[i], new[i + 2]) else {
                continue;
            };
            if a == b {
                continue;
            }
            let action = self.conf[0] >> (16 + 8 * i);
            let dir = match action >> (2 * u32::from(b)) & 3 {
                1 => 1,
                2 => -1,
                _ => 0,
            };
            delta += match action >> (if ctrl { 4 } else { 6 }) & 3 {
                0 => dir,
                1 => -dir,
                _ => 0,
            };
        }
        if delta == 0 {
            return false;
        }
        let prev = i32::from(self.count);
        let v = prev + delta;
        let values = |x: u32| [i32::from(x as i16), i32::from((x >> 16) as i16)];
        let [h, l] = values(self.effective[1]);
        let [t0, t1] = values(self.effective[0]);
        let hi = h > 0 && prev < h && v >= h;
        let lo = l < 0 && prev > l && v <= l;
        self.count = v as i16;
        let zero = if hi || lo {
            self.clear();
            Some(u8::from(lo))
        } else {
            match (prev.signum(), self.count.signum()) {
                (1, 0) => Some(0),
                (-1, 0) => Some(1),
                (-1, 1) => Some(2),
                (1, -1) => Some(3),
                _ => None,
            }
        };
        let mut bits = 0;
        for (matched, en, bit) in [
            (t1 == v, 15, 2),
            (t0 == v, 14, 3),
            (lo, 13, 4),
            (hi, 12, 5),
            (zero.is_some(), 11, 6),
        ] {
            if matched && self.conf[0] & (1 << en) != 0 {
                bits |= 1 << bit;
            }
        }
        if bits == 0 {
            return false;
        }
        if !pending {
            self.report &= 3;
        }
        if bits & 64 != 0 {
            self.report = (self.report & !3) | zero.unwrap();
        }
        self.report |= bits;
        true
    }
}
#[derive(Clone, PartialEq)]
pub(in crate::chip::esp32s3) struct Pcnt {
    units: [Unit; 4],
    ctrl: u32,
    date: u32,
    raw: u8,
    ena: u8,
    listen: u8,
    next: Option<u64>,
}
impl Default for Pcnt {
    fn default() -> Self {
        Self {
            units: Default::default(),
            ctrl: 0x55,
            date: 0x19072601,
            raw: 0,
            ena: 0,
            listen: 0,
            next: None,
        }
    }
}
impl Pcnt {
    fn mask(&self, gate: bool) -> u8 {
        if !gate {
            return 0;
        }
        self.units.iter().enumerate().fold(0, |m, (i, u)| {
            m | u8::from(self.ctrl >> (2 * i) & 3 == 0 && u.listening()) << i
        })
    }
    fn earliest(&self) -> Option<u64> {
        self.units
            .iter()
            .flat_map(|u| &u.lines)
            .map(|l| l.remaining)
            .filter(|r| *r != 0)
            .min()
    }
    pub(in crate::chip::esp32s3) fn clock(&mut self, gate: bool) {
        let listen = self.mask(gate);
        for (i, u) in self.units.iter_mut().enumerate() {
            if (listen ^ self.listen) & (1 << i) != 0 {
                u.lines = Default::default();
            }
        }
        self.listen = listen;
        self.next = self.earliest();
    }
    pub(in crate::chip::esp32s3) fn irq(&self) -> bool {
        self.raw & self.ena != 0
    }
    pub(in crate::chip::esp32s3) fn listening(&self) -> bool {
        self.listen != 0
    }
    pub(in crate::chip::esp32s3) fn distance(&self) -> Option<u64> {
        self.next
    }
    pub(in crate::chip::esp32s3) fn epoch(&mut self, old: u64, new: u64) {
        for l in self.units.iter_mut().flat_map(|u| &mut u.lines) {
            l.remaining = l.remaining.div_ceil(old) * new;
        }
        self.next = self.earliest();
    }
    pub(in crate::chip::esp32s3) fn sample(
        &mut self,
        period: u64,
        mut level: impl FnMut(u8) -> Option<bool>,
    ) {
        #[cfg(test)]
        super::p8_idle_controls::work(2);
        for (i, u) in self.units.iter_mut().enumerate() {
            let bit = 1 << i;
            if self.listen & bit == 0 {
                continue;
            }
            let old = u.accepted();
            u.sample(
                std::array::from_fn(|j| level(33 + (4 * i + j) as u8)),
                period,
            );
            if u.add(old, self.raw & bit != 0) {
                self.raw |= bit;
            }
        }
        self.next = self.earliest();
    }
    pub(in crate::chip::esp32s3) fn advance(&mut self, q: u64) {
        #[cfg(test)]
        super::p8_idle_controls::work(3);
        for (i, u) in self.units.iter_mut().enumerate() {
            let old = u.accepted();
            for l in &mut u.lines {
                if l.remaining != 0 {
                    l.remaining -= q;
                    if l.remaining == 0 {
                        l.accepted = l.raw;
                    }
                }
            }
            let bit = 1 << i;
            if u.add(old, self.raw & bit != 0) {
                self.raw |= bit;
            }
        }
        self.next = self.earliest();
    }
    pub(in crate::chip::esp32s3) fn peek(&self, off: u32) -> Option<u32> {
        if off & 3 != 0 {
            return None;
        }
        Some(match off {
            0..0x30 => self.units[(off / 12) as usize].conf[(off % 12 / 4) as usize],
            0x30..0x40 => u32::from(self.units[((off - 0x30) / 4) as usize].count as u16),
            0x40 => self.raw.into(),
            0x44 => (self.raw & self.ena).into(),
            0x48 => self.ena.into(),
            0x4c => 0,
            0x50..0x60 => self.units[((off - 0x50) / 4) as usize].report.into(),
            0x60 => self.ctrl,
            0xfc => self.date,
            _ => return None,
        })
    }
    pub(in crate::chip::esp32s3) fn write(&mut self, off: u32, v: u32) -> Result<(), &'static str> {
        if off & 3 != 0 {
            return Err("unaligned PCNT register");
        }
        match off {
            0..0x30 => {
                let i = (off / 12) as usize;
                let u = &mut self.units[i];
                let idx = (off % 12 / 4) as usize;
                if idx == 0 && (u.conf[0] ^ v) & 0x7ff != 0 {
                    for l in &mut u.lines {
                        l.remaining = 0;
                    }
                }
                u.conf[idx] = v;
                if self.ctrl & (1 << (2 * i)) != 0 {
                    u.clear();
                }
                self.clock(true);
            }
            0x48 => self.ena = (v & 15) as u8,
            0x4c => self.raw &= !(v as u8),
            0x60 => {
                self.ctrl = v & 0x100ff;
                for (i, u) in self.units.iter_mut().enumerate() {
                    if v & (1 << (2 * i)) != 0 {
                        u.clear();
                    }
                }
                self.clock(true);
            }
            0xfc => self.date = v,
            _ => return Err("unknown or read-only PCNT register"),
        }
        Ok(())
    }
    pub(in crate::chip::esp32s3) fn valid(
        &self,
        period: u64,
        gate: bool,
        reset: bool,
        mut level: impl FnMut(u8) -> Option<bool>,
    ) -> bool {
        if reset {
            return self == &Self::default();
        }
        self.ctrl & !0x100ff == 0
            && self.raw | self.ena < 16
            && self.mask(gate) == self.listen
            && self.next == self.earliest()
            && self.units.iter().enumerate().all(|(i, u)| {
                let held = self.ctrl & (1 << (2 * i)) != 0;
                (!held || u.count == 0 && u.effective == u.conf[1..])
                    && u.report <= 127
                    && (self.raw & (1 << i) == 0 || u.report & 0x7c != 0)
                    && u.lines.iter().enumerate().all(|(j, l)| {
                        if self.listen & (1 << i) == 0 {
                            *l == Line::default()
                        } else {
                            l.raw == level(33 + (4 * i + j) as u8)
                                && if l.remaining == 0 {
                                    l.accepted == l.raw
                                } else {
                                    l.raw.is_some()
                                        && l.accepted.is_some()
                                        && l.raw != l.accepted
                                        && l.remaining <= u.threshold() * period
                                }
                        }
                    })
            })
    }
    #[cfg(test)]
    pub(in crate::chip::esp32s3) fn corrupt(&mut self) {
        self.units[2].lines[1].remaining = 1;
    }
}
