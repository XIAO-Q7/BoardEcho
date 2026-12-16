//! World 0 SRAM protection. The CPU-side guard checks the bus address before
//! the interpreter touches the shared physical page (aliases have separate PMS).
use crate::chip::esp32s3::{edma, interrupt_matrix, D2};
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone)]
pub(in crate::chip::esp32s3) struct Pms {
    pub(in crate::chip::esp32s3) edma: edma::Edma,
    regs: [u32; 150],
    // Both CPU and GDMA resolve the same three split lines. Each entry
    // describes an entire 256-byte granule: area << 3 | CPU permissions.
    sram1: Box<[[u8; GRANULES]; 2]>,
    sources: u8,
    pub(in crate::chip::esp32s3) programmed: bool,
}
const GRANULES: usize = (0x3fcf0000 - 0x3fc88000) / 256;
const MON: [[usize; 3]; 2] = [[0xe4, 0x104, 0x19c], [0xf0, 0x114, 0x248]];
impl Default for Pms {
    fn default() -> Self {
        let mut r = Self {
            regs: [0; 150],
            sram1: Box::new([[0; GRANULES]; 2]),
            sources: 0,
            edma: Default::default(),
            programmed: false,
        };
        for off in (0..0x258).step_by(4) {
            if let Some((_, mask)) = Self::field(off) {
                r.regs[off / 4] = match off {
                    0x3c | 0x44 | 0x4c | 0x54 | 0x5c | 0x74 | 0x7c | 0x84 | 0x94 | 0xdc | 0xe0
                    | 0x9c | 0x134 | 0x144 | 0x1e0 | 0x1f0 | 0xac | 0x130 | 0x140 | 0x1dc
                    | 0x1ec | 0x100 | 0x148 | 0x14c | 0x1f4 | 0x1f8 => mask,
                    0xb4 => 3,
                    _ if MON.iter().flatten().any(|b| off == b + 4) => 3,
                    _ => 0,
                }
            }
        }
        r.rebuild_sram1();
        r
    }
}
impl Pms {
    fn field(off: usize) -> Option<(usize, u32)> {
        Some(match off {
            0x38 | 0x40 | 0x48 | 0x50 | 0x58 | 0x70 | 0x78 | 0x80 | 0x90 | 0xb0 | 0xc0 | 0xd8
            | 0x98 | 0xa8 | 0xfc | 0x124 | 0x1d0 => (off, 1),
            0x3c | 0x44 | 0x4c | 0x54 | 0x5c | 0x74 | 0x7c | 0x84 | 0x94 | 0x9c | 0xac => {
                (off - 4, 0xfff)
            }
            0xb4 => (0xb0, 3),
            0xb8 | 0xbc => (0xb0, 0),
            0xc4..=0xd4 => (0xc0, 0x3fffff),
            0xdc | 0xe0 => (0xd8, 0x1fffff),
            0x100 => (0xfc, 0xfffffff),
            0x130 | 0x140 => (0x124, 0x3cc3ffff),
            0x1dc | 0x1ec => (0x1d0, 0x3cc3ffff),
            0x134 | 0x144 => (0x124, 0xc00f),
            0x1e0 | 0x1f0 => (0x1d0, 0xc00f),
            0x148 => (0x124, 0x3fffff),
            0x14c => (0x124, 4095),
            0x1f4 => (0x1d0, 0x3fffff),
            0x1f8 => (0x1d0, 4095),
            _ => {
                let b = *MON.iter().flatten().find(|&&b| {
                    off >= b && off <= b + if matches!(b, 0xe4 | 0xf0) { 8 } else { 12 }
                })?;
                (
                    b,
                    match off - b {
                        0 => 1,
                        4 => 3,
                        _ => 0,
                    },
                )
            }
        })
    }
    pub(in crate::chip::esp32s3) fn read(&self, off: usize) -> Option<u32> {
        Self::field(off)
            .map(|_| self.regs[off / 4])
            .or_else(|| self.edma.read(off))
    }
    pub(in crate::chip::esp32s3) fn write(&mut self, off: usize, v: u32) -> bool {
        let Some((lock, mask)) = Self::field(off) else {
            return self.edma.write(off, v);
        };
        if mask == 0 {
            return false;
        }
        if self.regs[lock / 4] != 0 {
            return true;
        }
        self.regs[off / 4] = v & mask;
        if (off == 0xb4 || MON.iter().flatten().any(|&b| off == b + 4)) && v & 1 != 0 {
            self.regs[(off + 4) / 4] = 0;
            if !matches!(off, 0xe8 | 0xf4) {
                self.regs[(off + 8) / 4] = 0
            }
        }
        if matches!(off, 0xc4..=0xd4 | 0xe0 | 0x100) {
            self.rebuild_sram1();
        }
        self.sources = self.monitor_bits();
        self.programmed |= off >= 0xc0;
        true
    }
    fn above(&self, off: usize, a: u32, level: usize) -> bool {
        let v = self.regs[off / 4];
        match v >> (2 * level) & 3 {
            0 => false,
            2 => (a >> 8) & 255 >= (v >> 14) & 255,
            _ => true,
        }
    }
    fn split_area(&self, addr: u32, ins: bool) -> usize {
        let iaddr = if ins { addr } else { addr + 0x6f0000 };
        let level = ((iaddr - 0x40370000) >> 16) as usize;
        let lines = if ins {
            [0xc8, 0xcc, 0xc4]
        } else {
            [0xc4, 0xd0, 0xd4]
        };
        lines
            .iter()
            .take_while(|&&off| self.above(off, addr, level))
            .count()
    }
    fn entry(&self, ins: bool, i: usize) -> u8 {
        let addr = if ins { 0x40378000 } else { 0x3fc88000 } + 256 * i as u32;
        let area = self.split_area(addr, ins);
        let permissions = if ins {
            self.regs[0xe0 / 4] >> (3 * area) & 7
        } else {
            self.regs[0x100 / 4] >> (2 * area) & 3
        };
        ((area as u8) << 3) | permissions as u8
    }
    fn rebuild_sram1(&mut self) {
        for ins in [false, true] {
            for i in 0..GRANULES {
                self.sram1[usize::from(ins)][i] = self.entry(ins, i);
            }
        }
    }
    pub(in crate::chip::esp32s3) fn valid_pms_cache(&self) -> bool {
        self.sources == self.monitor_bits()
            && (0..2).all(|ins| {
                self.sram1[ins]
                    .iter()
                    .enumerate()
                    .all(|(i, &v)| v == self.entry(ins != 0, i))
            })
    }
    #[cfg(test)]
    pub(in crate::chip::esp32s3) fn corrupt_crypto_field(&mut self, n: usize) {
        if n == 0 {
            self.regs[0x70 / 4] = 2;
        } else {
            self.regs[0x7c / 4] = 4096;
        }
    }
    pub(in crate::chip::esp32s3) fn valid_uhci(&self) -> bool {
        self.regs[0x48 / 4] <= 1 && self.regs[0x4c / 4] <= 0xfff
    }
    pub(in crate::chip::esp32s3) fn valid_audio(&self) -> bool {
        [0x50, 0x58]
            .into_iter()
            .all(|off| self.regs[off / 4] <= 1 && self.regs[off / 4 + 1] <= 0xfff)
    }
    pub(in crate::chip::esp32s3) fn valid_sdmmc(&self) -> bool {
        self.regs[0xa8 / 4] <= 1
            && self.regs[0xac / 4] <= 4095
            && [0x130, 0x140, 0x1dc, 0x1ec]
                .into_iter()
                .all(|off| self.regs[off / 4] & !0x3cc3ffff == 0)
            && [0x124, 0x1d0]
                .into_iter()
                .all(|off| self.regs[off / 4] <= 1)
    }
    pub(in crate::chip::esp32s3) fn sdio_permits(&self, addr: u32, write: bool) -> bool {
        self.regs[0xac / 4] & (1 << (2 * self.dma_area(addr) + usize::from(write))) != 0
    }
    pub(in crate::chip::esp32s3) fn valid_otg(&self) -> bool {
        self.regs[0x98 / 4] <= 1
            && self.regs[0x9c / 4] <= 4095
            && [0x134, 0x144, 0x1e0, 0x1f0]
                .into_iter()
                .all(|o| self.regs[o / 4] & !0xc00f == 0)
    }
    pub(in crate::chip::esp32s3) fn usb_permits(&self, addr: u32, write: bool) -> bool {
        self.regs[0x9c / 4] & (1 << (2 * self.dma_area(addr) + usize::from(write))) != 0
    }
    fn dma_area(&self, addr: u32) -> usize {
        if addr < D2 {
            usize::from(self.sram1[0][((addr - 0x3fc88000) >> 8) as usize] >> 3)
        } else {
            4 + ((addr - D2) / 0x8000) as usize
        }
    }
    pub(in crate::chip::esp32s3) fn dma_permits(
        &self,
        request: u8,
        addr: u32,
        write: bool,
    ) -> bool {
        let area = self.dma_area(addr);
        let off = match request {
            0 => 0x3c,
            1 => 0x44,
            2 => 0x4c,
            3 => 0x54,
            4 => 0x5c,
            5 => 0x94,
            6 => 0x74,
            7 => 0x7c,
            8 => 0x84,
            _ => return false,
        };
        self.regs[off / 4] & (1 << (2 * area + usize::from(write))) != 0
    }
    pub(in crate::chip::esp32s3) fn dma_denied(&mut self, addr: u32, write: bool, len: usize) {
        if self.regs[0xb4 / 4] == 2 && self.regs[0xb8 / 4] & 1 == 0 {
            self.sources |= 1;
            self.regs[0xb8 / 4] = 1 | (((addr >> 4) & 0x3fffff) << 3);
            self.regs[0xbc / 4] =
                u32::from(write) | (((1u32 << len) - 1) << (addr & 15) & 0xffff) << 1;
        }
    }
    pub(in crate::chip::esp32s3) fn sources(&self) -> u128 {
        u128::from(self.sources) << interrupt_matrix::GDMA_PMS
    }
    fn monitor_bits(&self) -> u8 {
        let mut v = (self.regs[0xb8 / 4] & 1) as u8;
        for (i, mon) in MON.iter().enumerate() {
            for (j, &b) in mon.iter().enumerate() {
                v |= ((self.regs[(b + 8) / 4] & 1) as u8) << (1 + 4 * i + j)
            }
        }
        v
    }
    #[cfg(test)]
    pub(in crate::chip::esp32s3) fn permit(
        &mut self,
        core: usize,
        a: u32,
        len: u32,
        cause: u32,
    ) -> bool {
        let Some((bank, addr)) = self.denied(core, a, len, cause) else {
            return true;
        };
        self.latch_denial(core, bank, addr, len, cause);
        false
    }
    #[cold]
    pub(in crate::chip::esp32s3) fn latch_denial(
        &mut self,
        core: usize,
        bank: usize,
        addr: u32,
        len: u32,
        cause: u32,
    ) {
        let b = MON[core][bank] / 4;
        let wr = u32::from(cause == 29);
        if self.regs[b + 1] & 3 == 2 && self.regs[b + 2] & 1 == 0 {
            self.sources |= 1 << (1 + 4 * core + bank);
            self.regs[b + 2] = match bank {
                0 => {
                    1 | (wr << 1) | (u32::from(cause != 20) << 2) | (((addr >> 2) & 0xffffff) << 5)
                }
                1 => 1 | (((addr >> 4) & 0x3fffff) << 4),
                _ => 1 | (len.trailing_zeros() << 2) | (wr << 5),
            };
            if bank == 2 {
                self.regs[b + 3] = addr
            } else if bank == 1 {
                self.regs[b + 3] = wr | ((((1 << len) - 1) << (addr & 15)) & 65535) << 1
            }
        }
    }
    // Called by the per-access bus hook; keep the result in its caller.
    #[inline(always)]
    pub(in crate::chip::esp32s3) fn denied(
        &self,
        core: usize,
        a: u32,
        len: u32,
        cause: u32,
    ) -> Option<(usize, u32)> {
        if !self.programmed {
            return None;
        }
        let access = match cause {
            20 => 4,
            28 => 1,
            _ => 2,
        };
        let last = a.wrapping_add(len - 1);
        // All world-0 cuts in main SRAM are at least 256-byte aligned.
        // RTC FAST has word-granular cuts. Avoid a second permission lookup
        // for the usual single-region fetch, load or store.
        let mut addr = a;
        loop {
            let (bank, p, op) = match addr {
                0x40370000..=0x40377fff => (
                    0,
                    self.regs[0xe0 / 4] >> (12 + 3 * ((addr - 0x40370000) / 0x4000)),
                    access,
                ),
                0x40378000..=0x403dffff | 0x3fc88000..=0x3fceffff => {
                    let ins = addr >= 0x40000000;
                    let base = if ins { 0x40378000 } else { 0x3fc88000 };
                    let permissions =
                        self.sram1[usize::from(ins)][((addr - base) >> 8) as usize] & 7;
                    (usize::from(!ins), u32::from(permissions), access)
                }
                0x3fcf0000..=0x3fcfffff => (
                    1,
                    self.regs[0x100 / 4] >> (8 + 2 * ((addr - 0x3fcf0000) / 0x8000)),
                    access,
                ),
                0x60080000..=0x6008ffff | 0x60039000..=0x60039fff => (
                    2,
                    self.regs[[0x134, 0x1e0][core] / 4] >> if addr >= 0x60080000 { 14 } else { 2 },
                    if access == 2 { 1 } else { 2 },
                ),
                0x60028000..=0x60028fff => (
                    2,
                    self.regs[[0x130, 0x1dc][core] / 4] >> 8,
                    if access == 2 { 1 } else { 2 },
                ),
                0x600fe000..=0x600fffff => {
                    let off = [0x148, 0x1f4][core] / 4;
                    let hi = ((addr >> 2) & 2047) >= self.regs[off] & 2047;
                    (
                        2,
                        self.regs[off + 1] >> (3 * u32::from(hi)),
                        match access {
                            1 => 2,
                            2 => 1,
                            _ => 4,
                        },
                    )
                }
                _ => (0, u32::MAX, access),
            };
            if p & op == 0 {
                return Some((bank, addr));
            }
            if (addr ^ last) < 4
                || ((addr ^ last) < 256 && !(0x600fe000..=0x600fffff).contains(&addr))
            {
                break;
            }
            addr = last;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn world0_permissions_apply_at_byte_boundaries_and_stay_locked() {
        let mut p = Pms::default();
        assert!(p.write(0x148, 2));
        assert!(p.write(0x14c, 6 | (3 << 3)));
        assert!(p.write(0x124, 1));
        assert!(p.write(0x14c, 0xfff));
        assert!(p.write(0x1a0, 2));
        assert!(p.permit(0, 0x600fe004, 4, 20));
        assert!(!p.permit(0, 0x600fe008, 1, 20));
        assert!(p.permit(0, 0x600fe008, 4, 29));
        assert!(!p.permit(0, 0x600fe007, 2, 29));
        assert_ne!(p.sources(), 0);
        assert!(p.write(0x1a0, 3));
        assert_eq!(p.sources(), 0);
        let boundary = 0x40384000;
        let line = 0x3ff8 | (((boundary >> 8) & 255) << 14);
        for off in [0xc4, 0xc8, 0xcc, 0xd0, 0xd4] {
            assert!(p.write(off, line))
        }
        assert!(p.write(0xe0, 5 | (5 << 3) | (5 << 6)));
        assert!(p.write(0x100, 1 | (3 << 2) | (3 << 4) | (3 << 6)));
        assert!(p.permit(0, boundary - 4, 4, 20));
        assert!(!p.permit(0, boundary, 1, 20));
        assert!(p.permit(0, boundary - 0x6f0000, 4, 29));
        assert!(!p.permit(0, boundary - 0x6f0000 - 1, 1, 29));
    }
}
