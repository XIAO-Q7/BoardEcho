//! Register-level power status from legacy chip layers; no low-power CPU emulation.
use crate::component::*;
use std::collections::BTreeMap;
#[derive(Clone, Debug)]
pub struct Pwr {
    u5: bool,
    smps: bool,
    regs: BTreeMap<u32, u32>,
    pll_ready: bool,
}
impl Pwr {
    pub fn new(u5: bool, smps: bool) -> Self {
        let mut p = Self {
            u5,
            smps,
            regs: BTreeMap::new(),
            pll_ready: false,
        };
        p.reset(0);
        p
    }
    pub fn bit(&self, o: u32, b: u8) -> bool {
        self.r(o) & (1 << b) != 0
    }
    pub fn set_pll_ready(&mut self, on: bool) {
        self.pll_ready = on;
    }
    fn r(&self, o: u32) -> u32 {
        *self.regs.get(&o).unwrap_or(&0)
    }
    fn image(&self, o: u32) -> u32 {
        let v = self.r(o);
        if self.u5 {
            let vos = self.r(12);
            match o {
                12 => (vos & !(3 << 14)) | (1 << 15) | (((vos >> 18) & 1) << 14),
                0x3c => {
                    (v & !((1 << 1) | (1 << 15) | (3 << 16) | (15 << 24)))
                        | (self.r(0x10) & (15 << 24))
                        | if self.smps { self.r(8) & 2 } else { 0 }
                        | (1 << 15)
                        | (vos & (3 << 16))
                }
                _ => v,
            }
        } else {
            match o {
                0 => v & !12,
                4 => {
                    (v & !((1 << 14) | (1 << 16) | (1 << 17)))
                        | if self.pll_ready { 1 << 14 } else { 0 }
                        | (self.r(0) & ((1 << 16) | (1 << 17)))
                }
                _ => v,
            }
        }
    }
}
impl MmioDevice for Pwr {
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        super::access::check(o, a, 0x400)?;
        Ok(super::access::extract(self.image(o & !3), o, a.width))
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        self.peek(o, a)
    }
    fn write(&mut self, o: u32, v: u32, a: Access) -> Result<Effects, AccessError> {
        super::access::check(o, a, 0x400)?;
        let v = super::access::payload(v, o, a.width);
        let o = o & !3;
        if !self.u5 && o == 0 {
            let mut csr = self.r(4);
            if v & 4 != 0 {
                csr &= !1;
            }
            if v & 8 != 0 {
                csr &= !2;
            }
            self.regs.insert(4, csr);
        }
        self.regs.insert(o, v);
        Ok(Effects::default())
    }
}
impl Resettable for Pwr {
    fn reset(&mut self, _: u64) {
        self.regs = if self.u5 { U5.iter() } else { F4.iter() }
            .copied()
            .collect();
    }
}
const U5: &[(u32, u32)] = &[
    (0x000, 0x00000000),
    (0x004, 0x00000000),
    (0x008, 0x00000000),
    (0x00c, 0x00008000),
    (0x010, 0x00000000),
    (0x014, 0x00000000),
    (0x018, 0x00000000),
    (0x01c, 0x00000000),
    (0x020, 0x00000000),
    (0x024, 0x00000000),
    (0x028, 0x00000000),
    (0x02c, 0x00000000),
    (0x030, 0x00000000),
    (0x034, 0x00000000),
    (0x038, 0x00000000),
    (0x03c, 0x00008000),
    (0x040, 0x00000000),
    (0x044, 0x00000000),
    (0x048, 0x00000000),
    (0x04c, 0x00000000),
    (0x050, 0x00000000),
    (0x054, 0x00000000),
    (0x058, 0x00000000),
    (0x05c, 0x00000000),
    (0x060, 0x00000000),
    (0x064, 0x00000000),
    (0x068, 0x00000000),
    (0x06c, 0x00000000),
    (0x070, 0x00000000),
    (0x074, 0x00000000),
    (0x078, 0x00000000),
    (0x07c, 0x00000000),
    (0x080, 0x00000000),
    (0x084, 0x00000000),
    (0x088, 0x00000000),
    (0x08c, 0x00000000),
    (0x090, 0x00000000),
    (0x094, 0x00000000),
];
const F4: &[(u32, u32)] = &[(0x000, 0x0000c000), (0x004, 0x00000000)];
