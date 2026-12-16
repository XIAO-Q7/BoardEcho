//! STM32 fixed (F4) and programmable (U5) CRC.
//! Functional, instantaneous CRC; no AHB calculation latency model.
use crate::component::*;
#[derive(Clone, Debug)]
pub struct Crc {
    programmable: bool,
    crc: u32,
    idr: u32,
    cr: u32,
    init: u32,
    pol: u32,
    clock_on: bool,
}
impl Default for Crc {
    fn default() -> Self {
        Self::new()
    }
}
impl Crc {
    pub fn new() -> Self {
        Self::with_programmable(true)
    }
    pub fn with_programmable(programmable: bool) -> Self {
        Self {
            programmable,
            crc: u32::MAX,
            idr: 0,
            cr: 0,
            init: u32::MAX,
            pol: 0x04c1_1db7,
            clock_on: true,
        }
    }
    pub fn set_clock(&mut self, on: bool) {
        self.clock_on = on;
    }
    fn size(&self) -> u32 {
        [32, 16, 8, 7][((self.cr >> 3) & 3) as usize]
    }
    fn mask(&self) -> u32 {
        if self.size() == 32 {
            u32::MAX
        } else {
            (1 << self.size()) - 1
        }
    }
    pub fn feed(&mut self, data: u32, bits: u32) {
        let data = rev_in(data, bits, (self.cr >> 5) & 3);
        let n = self.size();
        let mask = self.mask();
        let pol = self.pol & mask;
        let mut crc = self.crc & mask;
        for i in (0..bits).rev() {
            let top = (crc >> (n - 1)) & 1;
            crc = (crc << 1) & mask;
            if top ^ ((data >> i) & 1) != 0 {
                crc ^= pol;
            }
        }
        self.crc = crc;
    }
    pub fn value(&self) -> u32 {
        let v = self.crc & self.mask();
        if self.cr & 128 != 0 {
            v.reverse_bits() >> (32 - self.size())
        } else {
            v
        }
    }
    fn reg(&self, o: u32) -> u32 {
        match o {
            0 => self.value(),
            4 => self.idr,
            8 => self.cr,
            16 if self.programmable => self.init,
            20 if self.programmable => self.pol,
            _ => 0,
        }
    }
}
fn rev_in(d: u32, bits: u32, mode: u32) -> u32 {
    let unit = match mode {
        0 => return d,
        1 => 8,
        2 => 16,
        _ => 32,
    }
    .min(bits);
    let mut out = 0;
    for k in 0..bits / unit {
        let part = (d >> (k * unit))
            & if unit == 32 {
                u32::MAX
            } else {
                (1 << unit) - 1
            };
        out |= (part.reverse_bits() >> (32 - unit)) << (k * unit);
    }
    out
}
impl MmioDevice for Crc {
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        super::access::check(o, a, 0x400)?;
        Ok(super::access::extract(self.reg(o & !3), o, a.width))
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        self.peek(o, a)
    }
    fn write(&mut self, o: u32, v: u32, a: Access) -> Result<Effects, AccessError> {
        super::access::check(o, a, 0x400)?;
        if !self.clock_on {
            return Ok(Effects::default());
        }
        if o & !3 == 0 {
            let bits = match a.width {
                Width::Byte => 8,
                Width::Half => 16,
                Width::Word => 32,
            };
            self.feed(v, bits);
        } else {
            let v = super::access::payload(v, o, a.width);
            match o & !3 {
                4 if self.programmable => self.idr = v,
                4 if o == 4 => self.idr = v & 0xff,
                8 => {
                    if self.programmable {
                        self.cr = v & 0xf8;
                    }
                    if v & 1 != 0 {
                        self.crc = self.init;
                    }
                }
                16 if self.programmable => {
                    self.init = v;
                    self.crc = v;
                }
                20 if self.programmable => self.pol = v,
                _ => {}
            }
        }
        Ok(Effects::default())
    }
    fn access_limitation(&self, _o: u32, v: Option<u32>, _a: Access) -> Option<AccessLimitation> {
        (v.is_some() && !self.clock_on).then_some(AccessLimitation::ClockDisabledWrite)
    }
}
impl Resettable for Crc {
    fn reset(&mut self, _now: u64) {
        let on = self.clock_on;
        *self = Self::with_programmable(self.programmable);
        self.clock_on = on;
    }
}
