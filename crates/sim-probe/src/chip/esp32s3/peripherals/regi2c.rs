//! Internal analog bus, decoded from the S3 ROM controller and IDF regi2c_defs.h.
//! Times are deterministic board model parameters, in 480 MHz clock quanta.
pub(in crate::chip::esp32s3) const BASE: u64 = 0x6000e000;
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Default)]
pub(in crate::chip::esp32s3) struct Bus {
    cfg: [u32; 3],
    cmd: [u32; 2],
    busy: [u64; 2],
    regs: [[u8; 16]; 4],
    pll_written: u16,
    pll_wait: Option<u64>,
    ocode_wait: Option<u64>,
}
impl Bus {
    fn target(addr: u8, reg: usize) -> Option<(usize, u32)> {
        Some(match (addr, reg) {
            (0x61, 0 | 3 | 5 | 6) => (0, 22),
            (0x66, 2..=6 | 9) => (1, 17),
            (0x69, 0..=7) => (2, 18),
            (0x6d, 4..=7 | 9 | 13) => (3, 14),
            _ => return None,
        })
    }
    pub(in crate::chip::esp32s3) fn valid(&self) -> bool {
        self.cmd.iter().zip(self.busy).all(|(&v, busy)| {
            if v == 0 {
                return busy == 0;
            }
            let reg = usize::from((v >> 8) as u8);
            busy <= 96
                && v >> 26 == 1
                && Self::target(v as u8, reg).is_some()
                && !(v as u8 == 0x61 && reg == 3 && v & (1 << 24) != 0)
        }) && self
            .regs
            .iter()
            .zip([0x61, 0x66, 0x69, 0x6d])
            .all(|(bank, addr)| {
                bank.iter()
                    .enumerate()
                    .all(|(r, &v)| v == 0 || Self::target(addr, r).is_some())
            })
            && self.pll_written & !0x27c == 0
            && self.pll_wait.is_none_or(|t| (1..=4800).contains(&t))
            && self.ocode_wait.is_none_or(|t| (1..=48000).contains(&t))
    }
    #[cfg(test)]
    pub(in crate::chip::esp32s3) fn corrupt_adc(&mut self, k: usize) {
        match k {
            16 => self.cmd[1] = 0x04000869,
            17 => self.regs[2][8] = 1,
            18 => self.busy[0] = 97,
            _ => unreachable!(),
        }
    }
    pub(in crate::chip::esp32s3) fn reset(&mut self, rtc: bool) {
        // Reset the digital REGI2C master, including any in-flight transaction.
        // On Core Reset the analog slaves have not lost power.
        let mut next = Self::default();
        if !rtc {
            next.regs = self.regs;
            next.ocode_wait = self.ocode_wait;
        }
        *self = next;
    }
    pub(in crate::chip::esp32s3) fn sar(&self) -> &[u8; 16] {
        &self.regs[2]
    }
    pub(in crate::chip::esp32s3) fn sar_ref(&self) -> bool {
        self.regs[2][7] & 0x1f == 0x14
    }
    pub(in crate::chip::esp32s3) fn read(&self, off: u64) -> Option<u32> {
        Some(match off {
            0 | 4 => {
                self.cmd[off as usize / 4] | (u32::from(self.busy[off as usize / 4] != 0) << 25)
            }
            0x40 | 0x44 | 0x48 => self.cfg[(off as usize - 0x40) / 4],
            _ => return None,
        })
    }
    pub(in crate::chip::esp32s3) fn write(&mut self, off: u64, v: u32, power: bool) -> bool {
        match off {
            0x40 => {
                if v & 8 != 0 && self.cfg[0] & 8 == 0 {
                    self.pll_written = 0;
                    self.pll_wait = None;
                    self.cfg[0] &= !(1 << 24)
                }
                self.cfg[0] = (self.cfg[0] & (1 << 24)) | (v & !(1 << 24));
                true
            }
            0x44 | 0x48 => {
                self.cfg[(off as usize - 0x40) / 4] = v;
                true
            }
            0 | 4 => {
                let host = off as usize / 4;
                let addr = v as u8;
                let reg = (v >> 8) as u8 as usize;
                let wr = v & (1 << 24) != 0;
                let Some((bank, gate)) = Self::target(addr, reg) else {
                    return false;
                };
                if self.busy[host] != 0
                    || v >> 26 != 1
                    || (!wr && self.cfg[1] & (1 << gate) != 0)
                    || (bank == 2 && reg < 7 && self.cfg[2] & (1 << 16) == 0)
                    || (bank == 1 && !power)
                    || wr && bank == 0 && reg == 3
                {
                    return false;
                }
                self.busy[host] = 96;
                self.cmd[host] = v;
                if wr {
                    let b = (v >> 16) as u8;
                    self.regs[bank][reg] = b;
                    if bank == 1 && self.cfg[0] & 12 == 8 {
                        self.pll_written |= 1 << reg;
                        if self.pll_written & 0x27c == 0x27c && matches!(self.regs[1][3], 4 | 8) {
                            self.pll_wait = Some(4800)
                        }
                    }
                    if bank == 0 && reg == 0 {
                        self.regs[0][3] &= !9;
                        self.ocode_wait = (b & 1 != 0).then_some(48000);
                    }
                } else {
                    self.cmd[host] = (v & !0xff0000) | (u32::from(self.regs[bank][reg]) << 16)
                }
                true
            }
            _ => false,
        }
    }
    pub(in crate::chip::esp32s3) fn next(&self) -> Option<u64> {
        self.busy
            .into_iter()
            .filter(|n| *n != 0)
            .chain(self.pll_wait)
            .chain(self.ocode_wait)
            .min()
    }
    pub(in crate::chip::esp32s3) fn tick(&mut self, q: u64, power: bool) {
        for t in &mut self.busy {
            *t = t.saturating_sub(q)
        }
        if !power {
            self.cfg[0] &= !(1 << 24);
            self.pll_wait = None
        }
        if let Some(t) = &mut self.pll_wait {
            *t = t.saturating_sub(q);
            if *t == 0 {
                self.cfg[0] |= 1 << 24;
                self.pll_wait = None
            }
        }
        if let Some(t) = &mut self.ocode_wait {
            *t = t.saturating_sub(q);
            if *t == 0 {
                self.regs[0][3] |= 9;
                self.ocode_wait = None
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pll_requires_power_programming_and_lock_time() {
        let mut b = Bus::default();
        assert!(b.write(0x40, 8, true));
        let word = |reg: u32, data: u32| 0x05000066 | (reg << 8) | (data << 16);
        assert!(!b.write(0, word(2, 0), false));
        b.tick(10000, true);
        assert_eq!(b.read(0x40).unwrap() >> 24 & 1, 0);
        for reg in [2, 3, 4, 5, 6, 9] {
            assert!(b.write(0, word(reg, 4), true));
            assert_ne!(b.read(0).unwrap() & (1 << 25), 0);
            b.tick(96, true);
        }
        b.tick(4800 - 97, true);
        assert_eq!(b.read(0x40).unwrap() >> 24 & 1, 0);
        b.tick(1, true);
        assert_eq!(b.read(0x40).unwrap() >> 24 & 1, 1);
        b.tick(1, false);
        assert_eq!(b.read(0x40).unwrap() >> 24 & 1, 0);
    }
}
