//! H5 auxiliary blocks. Positions, not host time. Nominal, not calibrated latencies.
use super::access;
use crate::component::*;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Sbs,
    Ramcfg,
    Crs,
    Vref,
    Dts,
    Dcache,
}
use Kind::*;
#[derive(Clone, Debug)]
pub struct Control {
    pub kind: Kind,
    regs: [u32; 84],
    due: [Option<u64>; 5],
    keys: [u8; 5],
    on: bool,
    hz: u64,
    div: u64,
    hsi: bool,
    hsi48: bool,
    lse: u64,
    paused: Option<u64>,
    pub(crate) cleared: u8,
    sync_start: Option<u64>,
    rejected: bool,
}
impl Control {
    pub fn new(kind: Kind) -> Self {
        let mut regs = [0; 84];
        match kind {
            Sbs => {
                regs[4] = 0xb4;
                regs[9] = 0xb4;
                regs[65] = 31;
                regs[69] = 0x88;
                regs[70] = 0x7878;
            }
            Crs => {
                regs[0] = 0x2000;
                regs[1] = 0x2022bb7f;
            }
            Vref => regs[0] = 2,
            // Virtual die: 100 kHz at 30 C, slope 250 Hz/C. Calibration belongs to the virtual part.
            Dts => {
                regs[2] = 1000;
                regs[4] = 250;
            }
            _ => {}
        }
        Self {
            kind,
            regs,
            due: [None; 5],
            keys: [0; 5],
            on: true,
            hz: 64_000_000,
            div: 1,
            hsi: false,
            hsi48: false,
            lse: 0,
            paused: None,
            cleared: 0,
            sync_start: None,
            rejected: false,
        }
    }
    pub fn clock(
        &mut self,
        on: bool,
        hz: u64,
        div: u64,
        hsi: bool,
        hs48: bool,
        lse: u64,
        now: u64,
    ) {
        if self.on && !on {
            self.paused = Some(now);
        }
        let origin = self.paused.unwrap_or(now);
        if on && (!self.on || hz != self.hz) {
            for due in self.due.iter_mut().flatten() {
                let left = due.saturating_sub(origin);
                *due = now.saturating_add(if matches!(self.kind, Ramcfg | Dcache) {
                    left
                } else {
                    left.saturating_mul(hz).div_ceil(self.hz.max(1))
                });
            }
            self.paused = None;
        }
        let changed = self.hsi48 != hs48 || self.lse != lse || self.on != on;
        self.on = on;
        self.hz = hz;
        self.div = div;
        self.hsi = hsi;
        self.hsi48 = hs48;
        self.lse = lse;
        if self.kind == Sbs {
            self.compensation(now);
        }
        if self.kind == Crs && changed {
            self.restart_sync(now);
        }
    }
    fn micros(&self, us: u64) -> u64 {
        (us * self.hz).div_ceil(1_000_000).max(1)
    }
    fn compensation(&mut self, now: u64) {
        for i in 0..2 {
            let bit = 256 << i;
            if !self.hsi || self.regs[68] & (1 << (2 * i)) == 0 {
                self.regs[68] &= !bit;
                self.due[i] = None;
            } else if self.on && self.regs[68] & bit == 0 && self.due[i].is_none() {
                self.due[i] = now.checked_add(self.micros(10));
            }
        }
    }
    pub(crate) fn wp(&self) -> u64 {
        u64::from(self.regs[22]) | (u64::from(self.regs[23]) << 32)
    }
    pub(crate) fn usb_sync(&mut self, now: u64) {
        if self.kind == Crs && self.regs[1] >> 28 & 3 == 2 {
            self.sync(now);
        }
    }
    fn restart_sync(&mut self, now: u64) {
        self.due[0] = None;
        self.sync_start = None;
        if self.on && self.hsi48 && self.regs[0] & 32 != 0 {
            let cfg = self.regs[1];
            let n = if cfg >> 28 & 3 == 1 && self.lse != 0 {
                (self.hz << ((cfg >> 24) & 7)).div_ceil(self.lse)
            } else {
                (2 * self.hz * u64::from((cfg & 65535) + 1)).div_ceil(48_000_000)
            };
            self.sync_start = Some(now);
            self.due[0] = now.checked_add(n.max(1));
        }
    }
    fn sync(&mut self, now: u64) {
        let Some(start) = self.sync_start else {
            return;
        };
        let cfg = self.regs[1];
        let count = now.saturating_sub(start).saturating_mul(48_000_000) / self.hz.max(1);
        let expected = u64::from((cfg & 65535) + 1);
        let error = count.abs_diff(expected).min(65535) as u32;
        let flag = if error <= (cfg >> 16) & 255 {
            1
        } else if error <= 2 * ((cfg >> 16) & 255) {
            2
        } else {
            0x104
        };
        self.regs[2] =
            (self.regs[2] & 0x7ff) | flag | (error << 16) | (u32::from(count < expected) << 15);
        self.restart_sync(now);
    }
    fn dts_start(&mut self, now: u64) {
        let v = self.regs[0];
        let n = u64::from((v >> 16) & 15);
        if n == 0 || v & 0xf00 != 0 {
            return;
        }
        let delay = if v & (1 << 20) == 0 {
            (self.hz * n).div_ceil(100_000)
        } else if self.lse != 0 {
            (self.hz * n).div_ceil(self.lse)
        } else {
            return;
        };
        self.due[1] = now.checked_add(delay.max(1));
    }
    fn ram(&mut self, o: usize, v: u32, now: u64) {
        let b = o / 16;
        let r = o % 16;
        if b == 3 || b > 4 {
            return;
        }
        match r {
            10 => {
                self.keys[b] = match (self.keys[b], v) {
                    (_, 0xca) => 1,
                    (1, 0x53) => 2,
                    _ => 0,
                }
            }
            0 => {
                if v & 256 != 0 {
                    if self.keys[b] == 2 && self.due[b].is_none() {
                        self.regs[o + 2] |= 256;
                        self.due[b] = now.checked_add([65536, 16384, 81920, 0, 1024][b]);
                    } else {
                        self.rejected = true;
                    }
                    self.keys[b] = 0;
                }
            }
            6 | 7 if b == 1 => self.regs[o] |= v,
            1 if b != 0 => self.regs[o] = v & 11,
            5 if b != 0 => self.regs[o - 3] &= !(v & 3),
            _ => {}
        }
    }
    pub fn has_irq(&self) -> bool {
        matches!(self.kind, Dcache | Dts | Crs | Ramcfg)
    }
}
impl IrqSource for Control {
    fn irq_level(&self) -> bool {
        self.on
            && match self.kind {
                Crs => self.regs[0] & self.regs[2] & 15 != 0,
                Dts => self.regs[8] & self.regs[9] & 0x77 != 0,
                Dcache => self.regs[1] & self.regs[2] & 0x16 != 0,
                Ramcfg => [16, 32, 64]
                    .into_iter()
                    .any(|i| self.regs[i + 1] & self.regs[i + 2] & 3 != 0),
                _ => false,
            }
    }
}
impl Timed for Control {
    fn next_deadline(&self) -> Option<u64> {
        if !self.on {
            return None;
        }
        self.due.iter().flatten().copied().min()
    }
    fn on_deadline(&mut self) -> Effects {
        let Some(now) = self.next_deadline() else {
            return Effects::default();
        };
        let i = self.due.iter().position(|d| *d == Some(now)).unwrap();
        self.due[i] = None;
        match self.kind {
            Sbs => self.regs[68] |= 256 << i,
            Vref => self.regs[0] |= 8,
            Dcache => {
                let flag = if self.regs[1] & 1 != 0 {
                    2
                } else if self.regs[10] > self.regs[11] {
                    4
                } else {
                    16
                };
                self.regs[1] = (self.regs[1] & !9) | flag;
            }
            Ramcfg => {
                self.regs[16 * i + 2] &= !256;
                self.cleared |= 1 << i;
            }
            Crs if self.regs[1] >> 28 & 3 == 1 && self.lse != 0 => self.sync(now),
            Crs => {
                self.regs[2] |= 0x204;
            }
            Dts if i == 0 => {
                self.regs[8] |= 0x8000;
                if self.regs[0] & 16 != 0 {
                    self.dts_start(now);
                }
            }
            Dts => {
                let n = u64::from((self.regs[0] >> 16) & 15);
                let asynchronous = self.regs[0] & (1 << 20) != 0;
                let sample = if asynchronous {
                    100_000 * n / self.lse.max(1)
                } else {
                    self.hz * n / (self.div * 100_000)
                }
                .min(65535) as u32;
                self.regs[7] = sample;
                let thresholds = self.regs[5];
                let flags = 1
                    | if sample < thresholds & 65535 { 2 } else { 0 }
                    | if sample > thresholds >> 16 { 4 } else { 0 };
                self.regs[8] |= flags << if asynchronous { 4 } else { 0 };
                if self.regs[0] & 17 == 17 {
                    self.dts_start(now);
                }
            }
        }
        Effects::default()
    }
}
impl Resettable for Control {
    fn reset(&mut self, _: u64) {
        *self = Self {
            on: self.on,
            hz: self.hz,
            div: self.div,
            hsi: self.hsi,
            hsi48: self.hsi48,
            lse: self.lse,
            ..Self::new(self.kind)
        };
    }
}
impl MmioDevice for Control {
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        access::check(o, a, 0x400)?;
        let word = self.regs.get(o as usize / 4).copied().unwrap_or(0);
        Ok(access::extract(word, o, a.width))
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        self.peek(o, a)
    }
    fn write(&mut self, o: u32, value: u32, a: Access) -> Result<Effects, AccessError> {
        access::check(o, a, 0x400)?;
        self.rejected = false;
        if !self.on {
            return Ok(Effects::default());
        }
        let r = o as usize / 4;
        let now = a.position;
        let bits = access::payload(value, o, a.width);
        let old = self.regs.get(r).copied().unwrap_or(0);
        let v = old & !access::payload(!0, o, a.width) | bits;
        match (self.kind, r) {
            (Sbs, 64) => self.regs[r] = v & 0xef0300,
            (Sbs, 65) => self.regs[r] = v & 31,
            (Sbs, 68) => {
                self.regs[r] = old & 768 | v & 15;
                self.compensation(now);
            }
            (Sbs, 70) => self.regs[r] = v & 65535,
            (Sbs, 72) => self.regs[r] |= bits & 15,
            (Ramcfg, _) => self.ram(r, bits, now),
            (Vref, 0) => {
                self.regs[0] = (v & 3) | if old & 1 != 0 { old & 0x70 } else { v & 0x70 };
                if v & 1 == 0 {
                    self.due[0] = None;
                } else if old & 1 == 0 {
                    self.due[0] = now.checked_add(self.micros(100));
                } else {
                    self.regs[0] |= old & 8;
                }
            }
            (Vref, 1) if self.regs[0] & 1 == 0 => self.regs[1] = v & 63,
            (Dcache, 0) => {
                self.regs[0] = v & 0x80330701;
                if self.due[0].is_none() && bits & 0x802 != 0 {
                    let inv = bits & 2 != 0;
                    self.regs[1] |= if inv { 1 } else { 8 };
                    let n = if inv {
                        256
                    } else {
                        2 + u64::from(self.regs[11].saturating_sub(self.regs[10]) >> 4)
                    };
                    self.due[0] = now.checked_add(n);
                }
            }
            (Dcache, 2) => self.regs[2] = v & 0x16,
            (Dcache, 3) => self.regs[1] &= !(bits & 0x16),
            (Dcache, 10 | 11) if self.due[0].is_none() => self.regs[r] = v & !15,
            (Crs, 0) => {
                self.regs[0] = v & 0x7f6f;
                if (v ^ old) & 32 != 0 {
                    self.restart_sync(now);
                }
                if bits & 128 != 0 {
                    self.sync(now);
                }
            }
            (Crs, 1) => {
                self.regs[1] = v & 0xb7ffffff;
                self.restart_sync(now);
            }
            (Crs, 3) => self.regs[2] &= !(bits & 15 | if bits & 4 != 0 { 0x700 } else { 0 }),
            (Dts, 0) => {
                self.regs[0] = v & 0x7f3f0f11;
                if v & 1 == 0 {
                    self.regs[8] &= !0x8000;
                    self.due = [None; 5];
                } else if old & 1 == 0 {
                    self.due[0] = now.checked_add(self.micros(50));
                } else if v & 16 == 0 {
                    self.due[1] = None;
                } else if old & 16 == 0 && self.regs[8] & 0x8000 != 0 {
                    self.dts_start(now);
                }
            }
            (Dts, 5) => self.regs[5] = v,
            (Dts, 9) => self.regs[9] = v & 0x77,
            (Dts, 10) => self.regs[8] &= !(bits & 0x77),
            _ => {}
        }
        Ok(Effects::default())
    }
    fn access_limitation(&self, o: u32, v: Option<u32>, _: Access) -> Option<AccessLimitation> {
        use AccessLimitation::*;
        if v.is_some() && !self.on {
            return Some(ClockDisabledWrite);
        }
        if v.is_some() && self.rejected {
            return Some(WriteProtected);
        }
        match (self.kind, o / 4) {
            (Dcache, 0) if v.is_some_and(|v| v & 1 != 0) => Some(RegisterStoredOnly),
            (Dcache, 0..=3 | 10 | 11)
            | (Vref, 0 | 1)
            | (Crs, 0..=3)
            | (Dts, 0 | 2 | 4 | 5 | 7..=10)
            | (Sbs, 68..=70) => None,
            (Sbs, 64) if v.is_none_or(|b| b & !0xe00000 == 0) => None,
            (Sbs, 64 | 65 | 72) => Some(RegisterStoredOnly),
            (Ramcfg, r)
                if matches!(r / 16, 0..=2 | 4) && matches!(r % 16, 0 | 2 | 10)
                    || matches!(r, 22 | 23) =>
            {
                None
            }
            _ => Some(RegisterNotModeled),
        }
    }
}
