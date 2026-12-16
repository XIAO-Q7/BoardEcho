//! Byte-addressed ULP core. One RC_FAST edge retires one instruction; peripheral
//! transfers complete on that same edge through the owning Devices bus.
mod compressed;
use super::Error;
use crate::chip::esp32s3::{RTC_SIZE, RTC_SLOW};
use icicle_vm::cpu::mem::{perm, Mmu};

#[derive(Clone, Default, PartialEq)]
pub(in crate::chip::esp32s3) struct Riscv {
    x: [u32; 32],
    pub(super) pc: u32,
    cycles: u64,
    instret: u64,
}

pub(in crate::chip::esp32s3) enum Transfer {
    None,
    Read(u64, usize),
    Write(u64, u32),
    Trap,
}

fn signed(v: u32, bits: u32) -> u32 {
    (((v << (32 - bits)) as i32) >> (32 - bits)) as u32
}

fn muldiv(f: u32, a: u32, b: u32) -> u32 {
    let (x, y) = (a as i32, b as i32);
    match f {
        0 => a.wrapping_mul(b),
        1 => ((i64::from(x) * i64::from(y)) >> 32) as u32,
        2 => ((i64::from(x) * i64::from(b)) >> 32) as u32,
        3 => ((u64::from(a) * u64::from(b)) >> 32) as u32,
        4 if b != 0 => x.wrapping_div(y) as u32,
        5 if b != 0 => a / b,
        4 | 5 => u32::MAX,
        6 if b != 0 => x.wrapping_rem(y) as u32,
        7 if b != 0 => a % b,
        _ => a,
    }
}

impl Riscv {
    pub(super) fn valid(&self) -> bool {
        self.x[0] == 0 && self.pc & 1 == 0
    }
    #[cfg(test)]
    pub(super) fn corrupt(&mut self, pc: bool) {
        if pc {
            self.pc |= 1
        } else {
            self.x[0] = 1
        }
    }
    pub(in crate::chip::esp32s3) fn set(&mut self, rd: usize, value: u32) {
        if rd != 0 {
            self.x[rd] = value
        }
    }

    fn fetch(&self, m: &mut Mmu) -> Result<Option<(u32, u32)>, Error> {
        let half = |m: &mut Mmu, pc| {
            m.read_u16(u64::from(RTC_SLOW + pc), perm::READ)
                .map(u32::from)
                .map_err(|_| "ULP-RISC-V instruction memory unavailable")
        };
        if self.pc >= RTC_SIZE {
            return Ok(None);
        }
        let lo = half(m, self.pc)?;
        Ok(if lo & 3 != 3 {
            compressed::expand(lo).map(|w| (w, 2))
        } else if self.pc <= RTC_SIZE - 4 {
            Some((lo | half(m, self.pc + 2)? << 16, 4))
        } else {
            None
        })
    }

    // Counter CSRs share their machine-mode halves and read-only user aliases.
    fn csr(&self, csr: u32, f: u32, src: u32, rs: usize, counters: &mut [u64; 2]) -> Option<u32> {
        let (counter, next) = match csr {
            0xb00 | 0xb80 | 0xc00 | 0xc80 => (self.cycles, &mut counters[0]),
            0xb02 | 0xb82 | 0xc02 | 0xc82 => (self.instret, &mut counters[1]),
            _ => return None,
        };
        let shift = if csr & 0x80 == 0 { 0 } else { 32 };
        let old = (counter >> shift) as u32;
        let new = match f & 3 {
            1 => src,
            2 | 3 if rs == 0 => return Some(old),
            2 => old | src,
            3 => old & !src,
            _ => return None,
        };
        if csr >= 0xc00 {
            return None;
        }
        // An explicit CSR write takes precedence over the implicit increment.
        *next = (counter & !(u64::from(u32::MAX) << shift)) | u64::from(new) << shift;
        Some(old)
    }

    pub(in crate::chip::esp32s3) fn step(&mut self, m: &mut Mmu) -> Result<Transfer, Error> {
        let Some((w, len)) = self.fetch(m)? else {
            return Ok(Transfer::Trap);
        };
        let rd = (w >> 7 & 31) as usize;
        let rs = (w >> 15 & 31) as usize;
        let a = self.x[rs];
        let b = self.x[(w >> 20 & 31) as usize];
        let f = w >> 12 & 7;
        let top = w >> 25;
        let imm = signed(w >> 20, 12);
        let link = self.pc.wrapping_add(len);
        let mut next = link;
        let mut bus = Transfer::None;
        let mut counters = [self.cycles.wrapping_add(1), self.instret.wrapping_add(1)];
        let value = match w & 127 {
            0x37 => Some(w & !4095),
            0x17 => Some(self.pc.wrapping_add(w & !4095)),
            0x6f => {
                let j =
                    ((w >> 31) << 20) | (w & 0xff000) | ((w >> 20 & 1) << 11) | (w >> 20 & 0x7fe);
                next = self.pc.wrapping_add(signed(j, 21));
                Some(link)
            }
            0x67 if f == 0 => {
                next = a.wrapping_add(imm) & !1;
                Some(link)
            }
            0x63 => {
                let take = match f {
                    0 => a == b,
                    1 => a != b,
                    4 => (a as i32) < b as i32,
                    5 => (a as i32) >= b as i32,
                    6 => a < b,
                    7 => a >= b,
                    _ => return Ok(Transfer::Trap),
                };
                if take {
                    let off =
                        (w >> 31 << 12) | ((w >> 7 & 1) << 11) | (top & 63) << 5 | (w >> 7 & 30);
                    next = self.pc.wrapping_add(signed(off, 13));
                }
                None
            }
            op @ (0x03 | 0x23) => {
                let load = op == 0x03;
                let width = match (load, f) {
                    (_, 0) | (true, 4) => 1,
                    (_, 1) | (true, 5) => 2,
                    (_, 2) => 4,
                    _ => return Ok(Transfer::Trap),
                };
                let addr = a.wrapping_add(if load {
                    imm
                } else {
                    signed(top << 5 | rd as u32, 12)
                });
                if addr & (width - 1) != 0 {
                    return Ok(Transfer::Trap);
                }
                if addr < RTC_SIZE {
                    let p = u64::from(RTC_SLOW + addr);
                    if load {
                        let v = match width {
                            1 => m.read_u8(p, perm::READ).map(u32::from),
                            2 => m.read_u16(p, perm::READ).map(u32::from),
                            _ => m.read_u32(p, perm::READ),
                        }
                        .map_err(|_| "ULP-RISC-V RTC memory load fault")?;
                        Some(if f < 2 { signed(v, width * 8) } else { v })
                    } else {
                        match width {
                            1 => m.write_u8(p, b as u8, perm::WRITE),
                            2 => m.write_u16(p, b as u16, perm::WRITE),
                            _ => m.write_u32(p, b, perm::WRITE),
                        }
                        .map_err(|_| "ULP-RISC-V RTC memory store fault")?;
                        None
                    }
                } else if width == 4 && (0x8000..0x10000).contains(&addr) {
                    let p = u64::from(0x6000_8000 + (addr & 0x1fff));
                    bus = if load {
                        Transfer::Read(p, rd)
                    } else {
                        Transfer::Write(p, b)
                    };
                    None
                } else {
                    return Ok(Transfer::Trap);
                }
            }
            0x13 => Some(match f {
                0 => a.wrapping_add(imm),
                2 => u32::from((a as i32) < imm as i32),
                3 => u32::from(a < imm),
                4 => a ^ imm,
                6 => a | imm,
                7 => a & imm,
                1 if top == 0 => a << (imm & 31),
                5 if top == 0 => a >> (imm & 31),
                5 if top == 32 => ((a as i32) >> (imm & 31)) as u32,
                _ => return Ok(Transfer::Trap),
            }),
            0x33 if top == 1 => Some(muldiv(f, a, b)),
            0x33 => Some(match (top, f) {
                (0, 0) => a.wrapping_add(b),
                (32, 0) => a.wrapping_sub(b),
                (0, 1) => a << (b & 31),
                (0, 2) => u32::from((a as i32) < b as i32),
                (0, 3) => u32::from(a < b),
                (0, 4) => a ^ b,
                (0, 5) => a >> (b & 31),
                (32, 5) => ((a as i32) >> (b & 31)) as u32,
                (0, 6) => a | b,
                (0, 7) => a & b,
                _ => return Ok(Transfer::Trap),
            }),
            0x0f if f <= 1 => None, // FENCE/FENCE.I: no buffered accesses or decode cache
            0x73 => {
                let src = if f & 4 != 0 { rs as u32 } else { a };
                let Some(old) = self.csr(w >> 20, f, src, rs, &mut counters) else {
                    return Ok(Transfer::Trap);
                };
                Some(old)
            }
            0x0b if f == 3 => None, // PicoRV32 maskirq, interrupt handlers not modeled
            _ => return Ok(Transfer::Trap),
        };
        if let Some(v) = value {
            self.set(rd, v)
        }
        self.pc = next;
        [self.cycles, self.instret] = counters;
        Ok(bus)
    }
}
