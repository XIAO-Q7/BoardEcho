//! STM32U585 AES v3, software keys. Blocks finish synchronously; BUSY has
//! no observable duration. Key registers are write-only, including after derivation.
use super::{
    access::{self, datatype},
    aes_cipher::Cipher,
};
use crate::component::*;

fn word(x: u128, i: u32) -> u32 {
    (x >> (32 * i)) as u32
}
fn put(x: &mut u128, i: u32, v: u32) {
    let shift = 32 * i;
    *x = (*x & !((u32::MAX as u128) << shift)) | ((v as u128) << shift);
}
fn ghash(mut x: u128, mut h: u128) -> u128 {
    let mut y = 0;
    for _ in 0..128 {
        if x >> 127 != 0 {
            y ^= h;
        }
        x <<= 1;
        h = (h >> 1) ^ if h & 1 != 0 { 0xe1 << 120 } else { 0 };
    }
    y
}
const EN: u32 = 1;
const IPRST: u32 = 1 << 31;

#[derive(Clone, Debug, Default)]
pub struct AesU5 {
    cr: u32,
    ier: u32,
    isr: u32,
    errors: u32,
    clock_disabled: bool,
    // Physical KEYR index (0 = least significant).
    key: [u32; 8],
    written: u8,
    iv: u128,
    mac: u128,
    hash_subkey: u128,
    tag_mask: u128,
    input: u128,
    count: u8,
    output: u128,
    remaining: u8,
}
impl AesU5 {
    pub fn set_clock(&mut self, on: bool) {
        self.clock_disabled = !on;
    }
    fn nk(&self) -> usize {
        if self.cr & (1 << 18) != 0 {
            8
        } else {
            4
        }
    }
    fn valid(&self) -> bool {
        let mask = u8::MAX >> (8 - self.nk());
        self.written & mask == mask
    }
    fn cipher(&self, derived: bool) -> Cipher {
        let mut key = self.key;
        let n = self.nk();
        key[..n].reverse();
        Cipher::new(&key[..n], derived)
    }
    fn chain(&self) -> u32 {
        ((self.cr >> 5) & 3) | ((self.cr >> 14) & 4)
    }
    fn phase(&self) -> u32 {
        (self.cr >> 13) & 3
    }
    fn mode(&self) -> u32 {
        (self.cr >> 3) & 3
    }
    fn ready(&self) -> bool {
        self.cr & EN != 0
            && self.remaining == 0
            && self.mode() != 1
            && !(self.chain() >= 3 && self.phase() == 0)
            && !(self.chain() == 4 && self.phase() == 3)
    }
    pub fn dma_request(&self, port: u8) -> bool {
        !self.clock_disabled
            && match port {
                0 => self.cr & (1 << 11) != 0 && self.ready(),
                1 => self.cr & (1 << 12) != 0 && self.remaining != 0 && self.isr & 1 != 0,
                _ => false,
            }
    }
    fn emit(&mut self, block: u128) {
        self.output = block;
        self.remaining = 4;
    }
    fn start(&mut self) {
        if !self.valid() {
            self.isr |= 4;
            self.cr &= !EN;
            return;
        }
        let cipher = self.cipher(false);
        if self.chain() == 3 {
            // Also reconstruct H when enabling a restored suspend context.
            self.hash_subkey = cipher.block(0, false);
        }
        if self.mode() == 1 {
            let n = self.nk();
            for (reg, k) in self.key.iter_mut().zip(cipher.tail(n).iter().rev()) {
                *reg = *k;
            }
        } else if self.chain() == 3 && self.phase() == 0 {
            self.mac = 0;
            // HAL loads ICB = nonce || 2; the tag uses the preceding counter.
            let mut j0 = self.iv;
            put(&mut j0, 0, (self.iv as u32).wrapping_sub(1));
            self.tag_mask = cipher.block(j0, false);
        } else if self.chain() == 4 && self.phase() == 0 {
            let b0 = self.iv;
            let l_minus_one = b0 >> 120 & 7;
            let ctr0 = (b0 & ((1u128 << 120) - 1) & (u128::MAX << (8 * (l_minus_one + 1))))
                | (l_minus_one << 120);
            self.mac = cipher.block(b0, false);
            self.tag_mask = cipher.block(ctr0, false);
            self.iv = ctr0 | 1;
        } else if self.chain() == 4 && self.phase() == 3 {
            self.emit(self.mac ^ self.tag_mask);
            self.isr |= 1;
            return;
        } else {
            return;
        }
        self.isr |= 1;
        self.cr &= !EN;
    }
    fn block(&mut self, x: u128) {
        let chain = self.chain();
        let dec = self.mode() >= 2;
        let cipher = self.cipher(self.mode() == 2 && chain <= 1);
        let mask = u128::MAX << (8 * ((self.cr >> 20) & 15));
        let h = self.hash_subkey;
        match (chain, self.phase()) {
            (0, _) => self.emit(cipher.block(x, dec)),
            (1, _) => {
                let out = if dec {
                    cipher.block(x, true) ^ self.iv
                } else {
                    cipher.block(x ^ self.iv, false)
                };
                self.iv = if dec { x } else { out };
                self.emit(out);
            }
            (3, 1) => self.mac = ghash(self.mac ^ x, h),
            (4, 1) => self.mac = cipher.block(self.mac ^ x, false),
            (2, _) | (3 | 4, 2) => {
                let out = x ^ cipher.block(self.iv, false);
                let next = (self.iv as u32).wrapping_add(1);
                if chain == 4 {
                    let bits = 8 * ((self.iv >> 120 & 7) + 1);
                    let m = (1u128 << bits) - 1;
                    self.iv = (self.iv & !m) | (self.iv.wrapping_add(1) & m);
                } else {
                    put(&mut self.iv, 0, next);
                }
                match chain {
                    3 => self.mac = ghash(self.mac ^ ((if dec { x } else { out }) & mask), h),
                    4 => {
                        self.mac =
                            cipher.block(self.mac ^ ((if dec { out } else { x }) & mask), false)
                    }
                    _ => {}
                }
                self.emit(out);
            }
            (3, 3) => {
                self.mac = ghash(self.mac ^ x, h);
                self.emit(self.mac ^ self.tag_mask);
            }
            _ => {
                self.errors |= 4;
                self.isr |= 2;
                return;
            }
        }
        self.isr |= 1;
    }
    fn reg(&self, o: u32) -> u32 {
        match o {
            0 => self.cr,
            4 => (self.isr & 1) | self.errors | ((self.valid() as u32) << 7),
            12 if self.remaining != 0 => datatype(
                word(self.output, u32::from(self.remaining - 1)),
                self.cr >> 1,
            ),
            0x20..=0x2c => word(self.iv, (o - 0x20) / 4),
            0x40..=0x4c => word(self.mac, (o - 0x40) / 4),
            0x50..=0x5c => word(self.tag_mask, (o - 0x50) / 4),
            0x300 => self.ier,
            0x304 => self.isr,
            _ => 0,
        }
    }
    fn store(&mut self, o: u32, v: u32) {
        if self.cr & IPRST != 0 && o != 0 {
            return;
        }
        match o {
            0 if v & IPRST != 0 => {
                self.reset(0);
                self.cr = IPRST;
            }
            0 => {
                let old = self.cr;
                self.cr = v & 0xfffd_787f;
                if (v ^ old) & (1 << 18) != 0 {
                    self.written = 0;
                }
                if v & EN == 0 {
                    self.count = 0;
                    self.remaining = 0;
                }
                if v & EN != 0
                    && (old & EN == 0
                        || ((old ^ v) & (3 << 13) != 0 && self.chain() == 4 && self.phase() == 3))
                {
                    self.start();
                }
            }
            8 if self.ready() => {
                // The HAL writes the GCM length block as native numeric bit counts
                // in every DATATYPE; the final phase bypasses input swapping.
                let v = if self.chain() == 3 && self.phase() == 3 {
                    v
                } else {
                    datatype(v, self.cr >> 1)
                };
                self.input = (self.input << 32) | u128::from(v);
                self.count += 1;
                if self.count == 4 {
                    self.count = 0;
                    self.block(self.input);
                }
            }
            8 => {
                self.errors |= 4;
                self.isr |= 2;
            }
            0x10..=0x1c | 0x30..=0x3c if self.cr & EN == 0 => {
                let i = if o < 0x20 {
                    (o - 0x10) / 4
                } else {
                    4 + (o - 0x30) / 4
                } as usize;
                self.key[i] = v;
                self.written |= 1 << i;
            }
            0x20..=0x2c => put(&mut self.iv, (o - 0x20) / 4, v),
            0x40..=0x4c => put(&mut self.mac, (o - 0x40) / 4, v),
            0x50..=0x5c => put(&mut self.tag_mask, (o - 0x50) / 4, v),
            0x300 => self.ier = v & 15,
            0x308 => {
                self.isr &= !(v & 15);
                if v & 2 != 0 {
                    self.errors = 0;
                }
            }
            _ => {}
        }
    }
}
impl Resettable for AesU5 {
    fn reset(&mut self, _: u64) {
        *self = Self {
            clock_disabled: self.clock_disabled,
            ..Default::default()
        };
    }
}
impl IrqSource for AesU5 {
    fn irq_level(&self) -> bool {
        !self.clock_disabled && self.ier & self.isr != 0
    }
}
impl MmioDevice for AesU5 {
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        access::check(o, a, 0x400)?;
        Ok(access::extract(self.reg(o & !3), o, a.width))
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        let v = self.peek(o, a)?;
        if !self.clock_disabled && o & !3 == 12 && self.cr & IPRST == 0 {
            if self.remaining == 0 {
                self.errors |= 2;
                self.isr |= 2;
            } else {
                self.remaining -= 1;
                if self.remaining == 0 {
                    self.isr &= !1;
                }
            }
        }
        Ok(v)
    }
    fn write(&mut self, o: u32, v: u32, a: Access) -> Result<Effects, AccessError> {
        access::check(o, a, 0x400)?;
        if !self.clock_disabled {
            self.store(o & !3, access::payload(v, o, a.width));
        }
        Ok(Effects::default())
    }
}
#[cfg(test)]
#[path = "aes_u5_tests.rs"]
mod tests;
