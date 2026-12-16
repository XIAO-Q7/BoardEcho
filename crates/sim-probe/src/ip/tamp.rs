//! STM32U5 backup registers and monotonic counter (no external tamper inputs).
use super::access;
use crate::component::*;

#[derive(Clone, Debug, Default)]
pub struct Tamp {
    regs: [u32; 22],
    backup: [u32; 32],
    dbp: bool,
}
impl Tamp {
    pub fn set_supply(&mut self, on: bool) {
        self.dbp = on;
    }
    pub fn irq_level(&self) -> bool {
        self.regs[0x30 / 4] & self.regs[0x2c / 4] != 0
    }
    fn reg(&self, o: u32) -> u32 {
        match o {
            0x34 => self.regs[0x30 / 4] & self.regs[0x2c / 4],
            0x100..=0x17c => self.backup[((o - 0x100) / 4) as usize],
            0..=0x54 => self.regs[(o / 4) as usize],
            _ => 0,
        }
    }
}
impl MmioDevice for Tamp {
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        access::check(o, a, 0x400)?;
        Ok(access::extract(self.reg(o & !3), o, a.width))
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        self.peek(o, a)
    }
    fn write(&mut self, o: u32, v: u32, a: Access) -> Result<Effects, AccessError> {
        access::check(o, a, 0x400)?;
        if self.dbp {
            let w = o & !3;
            let bits = access::payload(v, o, a.width);
            let v = self.reg(w) & !access::payload(u32::MAX, o, a.width) | bits;
            match w {
                0x00..=0x10 | 0x1c..=0x24 | 0x2c | 0x54 => self.regs[(w / 4) as usize] = v,
                0x40 => self.regs[16] = self.regs[16].wrapping_add(1),
                0x3c => self.regs[12] &= !bits,
                0x100..=0x17c => self.backup[((w - 0x100) / 4) as usize] = v,
                _ => {}
            }
        }
        Ok(Effects::default())
    }
    fn access_limitation(&self, _: u32, v: Option<u32>, _: Access) -> Option<AccessLimitation> {
        (!self.dbp && v.is_some()).then_some(AccessLimitation::WriteProtected)
    }
}
impl Resettable for Tamp {
    fn reset(&mut self, _: u64) {
        *self = Self::default();
    }
}
