//! Paired 12-bit SAR converters with independent sequencers, shared CCR.
use super::*;
use crate::ip::access;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sar {
    Wide,
    Master12,
    Slave12,
}
#[derive(Debug, Clone, Default)]
pub struct Common {
    pub(crate) clock_disabled: bool,
    pub(crate) ccr: u32,
    pub(crate) data: [(u32, u32); 2],
}
impl MmioDevice for Common {
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        access::check(o, a, 0x100)?;
        let [first, second] = self.data;
        let word = match o & !3 {
            0 => first.0 | (second.0 << 16),
            8 => self.ccr,
            12 => first.1 | (second.1 << 16),
            _ => 0,
        };
        Ok(if self.clock_disabled {
            0
        } else {
            access::extract(word, o, a.width)
        })
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        self.peek(o, a)
    }
    fn write(&mut self, o: u32, v: u32, a: Access) -> Result<Effects, AccessError> {
        access::check(o, a, 0x100)?;
        if !self.clock_disabled && o & !3 == 8 {
            self.ccr = ((self.ccr & !access::payload(!0, o, a.width))
                | access::payload(v, o, a.width))
                & 0x01ffef1f;
        }
        Ok(Effects::default())
    }
    fn access_limitation(&self, o: u32, v: Option<u32>, a: Access) -> Option<AccessLimitation> {
        let bits = access::payload(v?, o, a.width) & 0xef1f;
        if self.clock_disabled {
            return Some(AccessLimitation::ClockDisabledWrite);
        }
        (o & !3 == 8 && bits != 0).then_some(AccessLimitation::BitsNotModeled { bits })
    }
}
impl Resettable for Common {
    fn reset(&mut self, _: u64) {
        self.ccr = 0;
        self.data = [(0, 0); 2];
    }
}
impl Adc {
    pub(crate) fn set_common(&mut self, v: u32) {
        self.set(0x308, v);
    }
    pub(crate) fn state(&self) -> (u32, u32) {
        (self.r(0) & 0x7ff, self.image(0x40) & 0xffff)
    }
    pub(super) fn paired(&self) -> bool {
        self.params.sar != Sar::Wide
    }
    pub(super) fn resolution(&self) -> u32 {
        if self.paired() {
            12 - 2 * ((self.r(12) >> 3) & 3)
        } else {
            14 - 2 * ((self.r(12) >> 2) & 3)
        }
    }
    pub(super) fn ratio(&self) -> f64 {
        let sync = (self.r(0x308) >> 16) & 3;
        if self.paired() && sync != 0 {
            return self.bus_ratio * f64::from(1 << (sync - 1));
        }
        let presc = [1, 2, 4, 6, 8, 10, 12, 16, 32, 64, 128, 256]
            .get(((self.r(0x308) >> 18) & 15) as usize)
            .copied()
            .unwrap_or(256);
        self.kernel * f64::from(presc)
    }
    pub(super) fn timings(&self, smp: usize) -> (u64, u64) {
        // Half ADC clock units. Round the TOTAL, not the two phases independently.
        let mut half = [5, 13, 25, 49, 95, 185, 495, 1281][smp];
        if smp == 0 && self.r(0x14) >> 31 != 0 {
            half += 2;
        }
        let positions = |n: u32| (f64::from(n) * 0.5 * self.ratio()).ceil().max(1.) as u64;
        (positions(half), positions(half + 2 * self.resolution() + 1))
    }
    pub(super) fn input12(&mut self, ch: usize) -> f64 {
        let ccr = self.r(0x308);
        match (self.params.sar, ch) {
            (Sar::Master12, 17) if ccr & (1 << 22) != 0 => self.params.vrefint,
            (Sar::Master12, 16) if ccr & (1 << 23) != 0 => self.params.vsense,
            (Sar::Slave12, 16) if ccr & (1 << 24) != 0 => self.params.vbat / 4.,
            _ => match self.inputs.get(ch) {
                Some(AnalogValue::Volts(v)) => *v,
                _ => {
                    self.invalid_inputs |= 1 << ch;
                    0.
                }
            },
        }
    }
    pub(super) fn result12(&mut self, ch: usize, inj: bool) -> u32 {
        let bits = self.resolution();
        let cfgr = self.r(12);
        let cfgr2 = self.r(16);
        let sh = if cfgr2 & (if inj { 2 } else { 1 }) != 0 {
            (cfgr2 >> 5) & 15
        } else {
            0
        };
        let mut code = (self.ovs.0 >> sh) as u32 & 0xffff;
        let raw = (code << (12 - bits)) & 0xfff;
        if cfgr & (if inj { 1 << 24 } else { 1 << 23 }) != 0
            && (cfgr & (1 << 22) == 0 || (cfgr >> 26) & 31 == ch as u32)
        {
            let tr = self.r(0x20);
            if raw < (tr & 4095) || raw > ((tr >> 16) & 4095) {
                self.flag(128);
            }
        }
        for k in 0..2 {
            let tr = self.r(0x24 + 4 * k);
            if self.r(0xa0 + 4 * k) & (1 << ch) != 0
                && (raw >> 4 < (tr & 255) || raw >> 4 > ((tr >> 16) & 255))
            {
                self.flag(256 << k);
            }
        }
        for k in 0..4 {
            let o = self.r(0x60 + 4 * k);
            if o >> 31 != 0 && (o >> 26) & 31 == ch as u32 {
                let off = ((o & 4095) >> (12 - bits)) as i32;
                let val = code as i32 + if o & (1 << 24) != 0 { off } else { -off };
                code = if o & (1 << 25) != 0 {
                    val.clamp(0, (1 << bits) - 1) as u32
                } else {
                    val as u32 & 65535
                };
                break;
            }
        }
        if cfgr & (1 << 15) != 0 {
            (code << (16 - bits)) & 0xffff
        } else {
            code
        }
    }
    pub(super) fn power(&mut self, mut v: u32, now: u64) -> u32 {
        let old = self.r(8);
        if old & 1 != 0 {
            v = (v & 0x3f) | (old & 0x70000000);
        }
        if v & (3 << 28) != 1 << 28 {
            self.ready_at = None;
            self.cal_at = None;
            return v & 0x70000000;
        }
        if self.cal_at.is_some() {
            return old;
        }
        if v >> 31 != 0 && old & 1 == 0 && self.ratio() > 0. {
            // Nominal, not silicon-calibrated. ADEN is inhibited until completion.
            self.cal_at = now.checked_add(self.cycles(128));
            return v & 0xf0000000;
        }
        if v & 1 != 0 && old & 1 == 0 && self.ratio() > 0. && self.supply {
            self.ready_at = now.checked_add(self.cycles(2));
            return (v & 0x70000000) | 1;
        }
        v & 0x7000003f
    }
}
