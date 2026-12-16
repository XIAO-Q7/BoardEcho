//! U585 HASH. Keep the final input block until the following word or DCAL:
//! firmware can specify NBLW *after* writing DIN, even at a block boundary.
use super::{
    access::{self, datatype},
    hash_compress::Algorithm,
};
use crate::component::*;
#[derive(Clone, Debug, Default)]
struct Stream {
    state: [u32; 8],
    blocks: u64,
    buf: [u32; 16],
    used: usize,
}
impl Stream {
    fn new(a: Algorithm) -> Self {
        Self {
            state: a.initial(),
            ..Default::default()
        }
    }
    fn compress(&mut self, a: Algorithm) {
        a.compress(&mut self.state, &self.buf);
        self.blocks = self.blocks.wrapping_add(1);
        self.used = 0;
        self.buf = [0; 16];
    }
    fn push(&mut self, a: Algorithm, v: u32) {
        if self.used == 16 {
            self.compress(a);
        }
        self.buf[self.used] = v;
        self.used += 1;
    }
    fn bits(&self, n: u32) -> usize {
        self.used * 32
            - if self.used == 0 || n == 0 {
                0
            } else {
                32 - n as usize
            }
    }
    fn trim(&mut self, n: u32) {
        if n != 0 && self.used > 0 {
            self.buf[self.used - 1] &= u32::MAX << (32 - n);
        }
    }
    fn finish(mut self, a: Algorithm, n: u32) -> [u32; 8] {
        let bits = self.bits(n);
        let len = self.blocks.wrapping_mul(512).wrapping_add(bits as u64);
        self.trim(n);
        if bits == 512 {
            self.compress(a);
        }
        let pos = bits % 512;
        self.buf[pos / 32] |= 1 << (31 - pos % 32);
        if pos >= 448 {
            self.compress(a);
        }
        if a == Algorithm::Md5 {
            self.buf[14] = (len as u32).swap_bytes();
            self.buf[15] = ((len >> 32) as u32).swap_bytes();
        } else {
            self.buf[14] = (len >> 32) as u32;
            self.buf[15] = len as u32;
        }
        self.compress(a);
        if a == Algorithm::Md5 {
            self.state = self.state.map(u32::swap_bytes);
        }
        self.state[a.size()..].fill(0);
        self.state
    }
}
#[derive(Clone, Debug)]
pub struct HashU5 {
    clock: bool,
    cr: u32,
    nblw: u32,
    imr: u32,
    flags: u32,
    started: bool,
    stream: Stream,
    phase: u8,
    inner: [u32; 8],
    digest: [u32; 8],
    spare: [u32; 9],
}
impl Default for HashU5 {
    fn default() -> Self {
        Self {
            clock: true,
            cr: 0,
            nblw: 0,
            imr: 0,
            flags: 1,
            started: false,
            stream: Stream::default(),
            phase: 0,
            inner: [0; 8],
            digest: [0; 8],
            spare: [0; 9],
        }
    }
}
impl HashU5 {
    pub fn set_clock(&mut self, on: bool) {
        self.clock = on;
    }
    pub fn dma_request(&self) -> bool {
        self.clock && self.cr & 8 != 0 && self.flags & 2 == 0
    }
    pub fn dma_done(&mut self) {
        // HASH_DMAXferCplt clears DMAE in software. MDMAT inhibits
        // padding at this boundary so the next buffer continues the stream.
        if self.cr & (8 | 1 << 13) == 8 {
            self.finalize();
        }
    }
    fn algo(&self) -> Algorithm {
        Algorithm::from_cr(self.cr)
    }
    fn finalize(&mut self) {
        let a = self.algo();
        let mut stream = std::mem::replace(&mut self.stream, Stream::new(a));
        self.flags = 1;
        if self.cr & 64 == 0 {
            self.digest = stream.finish(a, self.nblw);
            self.flags |= 2;
            return;
        }
        if self.phase == 1 {
            self.inner = stream.finish(a, self.nblw);
            self.phase = 2;
            return;
        }
        // Step 3 consumes the key supplied again by firmware (not a cached K0).
        stream.trim(self.nblw);
        let mut k0 = [0; 16];
        if self.cr & (1 << 16) != 0 && stream.blocks != 0 {
            k0[..8].copy_from_slice(&stream.finish(a, self.nblw));
        } else {
            k0.copy_from_slice(&stream.buf);
        }
        let outer = self.phase == 2;
        self.stream.buf = k0.map(|x| x ^ if outer { 0x5c5c5c5c } else { 0x36363636 });
        self.stream.compress(a);
        if outer {
            for &w in &self.inner[..a.size()] {
                self.stream.push(a, w);
            }
            self.digest = self.stream.clone().finish(a, 0);
            self.flags |= 2;
            self.phase = 0;
        } else {
            self.phase = 1;
        }
    }
    // The CSR layout is opaque to HAL. All state is encoded in the guest's
    // 54 words; restore does not require a host snapshot or a matching device.
    fn csr(&self, i: usize) -> u32 {
        match i {
            0..=7 => self.stream.state[i],
            8..=23 => self.stream.buf[i - 8],
            24 => self.stream.blocks as u32,
            25 => (self.stream.blocks >> 32) as u32,
            26 => self.stream.used as u32,
            27 => u32::from(self.phase),
            28 => self.flags | (u32::from(self.started) << 2),
            29..=36 => self.inner[i - 29],
            37..=44 => self.digest[i - 37],
            _ => self.spare[i - 45],
        }
    }
    fn restore(&mut self, i: usize, v: u32) {
        match i {
            0..=7 => self.stream.state[i] = v,
            8..=23 => self.stream.buf[i - 8] = v,
            24 => self.stream.blocks = (self.stream.blocks & !0xffff_ffff) | u64::from(v),
            25 => self.stream.blocks = (self.stream.blocks & 0xffff_ffff) | (u64::from(v) << 32),
            26 => self.stream.used = v.min(16) as usize,
            27 => self.phase = (v % 3) as u8,
            28 => {
                self.flags = v & 3;
                self.started = v & 4 != 0;
            }
            29..=36 => self.inner[i - 29] = v,
            37..=44 => self.digest[i - 37] = v,
            _ => self.spare[i - 45] = v,
        }
    }
    fn reg(&self, o: u32) -> u32 {
        let n = self.stream.used as u32;
        match o {
            0 => self.cr | ((n & 15) << 8) | (u32::from(n != 0) << 12),
            8 => self.nblw,
            12..=28 => self.digest[((o - 12) / 4) as usize],
            0x310..=0x32c => self.digest[((o - 0x310) / 4) as usize],
            0x20 => self.imr,
            0x24 => {
                self.flags
                    | ((self.cr & 8) >> 1)
                    | (n << 9)
                    | (u32::from(n != 0) << 15)
                    | (if self.started { 16 - n } else { 0 } << 16)
            }
            0xf8..=0x1cc => self.csr(((o - 0xf8) / 4) as usize),
            _ => 0,
        }
    }
    fn store(&mut self, o: u32, v: u32) {
        match o {
            0 => {
                self.cr = v & 0x72078;
                if v & 4 != 0 {
                    self.stream = Stream::new(self.algo());
                    self.inner = [0; 8];
                    self.digest = [0; 8];
                    self.flags = 1;
                    self.phase = 0;
                    self.started = true;
                }
            }
            4 => {
                let a = self.algo();
                let boundary = self.stream.used == 16;
                self.stream.push(a, datatype(v, self.cr >> 4));
                self.flags = u32::from(boundary);
            }
            8 => {
                self.nblw = v & 31;
                if v & 256 != 0 {
                    self.finalize();
                }
            }
            0x20 => self.imr = v & 3,
            0x24 => self.flags &= v,
            0xf8..=0x1cc => self.restore(((o - 0xf8) / 4) as usize, v),
            _ => {}
        }
    }
}
impl Resettable for HashU5 {
    fn reset(&mut self, _: u64) {
        *self = Self {
            clock: self.clock,
            ..Default::default()
        };
    }
}
impl IrqSource for HashU5 {
    fn irq_level(&self) -> bool {
        self.clock && self.flags & self.imr != 0
    }
}
impl MmioDevice for HashU5 {
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        access::check(o, a, 0x400)?;
        Ok(access::extract(self.reg(o & !3), o, a.width))
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        self.peek(o, a)
    }
    fn write(&mut self, o: u32, v: u32, a: Access) -> Result<Effects, AccessError> {
        access::check(o, a, 0x400)?;
        if self.clock {
            self.store(o & !3, access::payload(v, o, a.width));
        }
        Ok(Effects::default())
    }
}
#[cfg(test)]
#[path = "hash_u5_tests.rs"]
mod tests;
