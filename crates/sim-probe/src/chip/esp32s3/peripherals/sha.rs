//! SHA register windows. State words are kept in algorithm (big-endian)
//! significance; the MMIO bus presents their bytes as little-endian words.
use super::{
    crypto::{sha1, sha512},
    gdma::Gdma,
};
use crate::adapters::json::{sha256_compress, SHA256_IV};
pub(in crate::chip::esp32s3) const BASE: u64 = 0x6003_b000;
#[derive(Clone, PartialEq)]
struct Job {
    dma: bool,
    h: [u32; 16],
    block: [u8; 128],
    filled: usize,
    left: u32,
    q: u64,
    error: bool,
}
#[derive(Clone, PartialEq)]
pub(in crate::chip::esp32s3) struct Sha {
    mode: u32,
    message: [u32; 32],
    state: [u32; 16],
    pending: Option<([u32; 8], [u32; 16])>,
    job: Option<Job>,
    suffix: u32,
    length: u32,
    count: u32,
    ena: bool,
    raw: bool,
    date: u32,
}
impl Default for Sha {
    fn default() -> Self {
        Self {
            mode: 0,
            message: [0; 32],
            state: [0; 16],
            pending: None,
            job: None,
            suffix: 0,
            length: 0,
            count: 0,
            ena: false,
            raw: false,
            date: 0x20190402,
        }
    }
}
fn lanes(h: [u64; 8]) -> [u32; 16] {
    std::array::from_fn(|i| {
        if i % 2 == 0 {
            (h[i / 2] >> 32) as u32
        } else {
            h[i / 2] as u32
        }
    })
}
impl Sha {
    pub fn legacy(&self) -> bool {
        self.pending.is_some()
    }
    pub fn irq(&self) -> bool {
        self.ena && self.raw
    }
    pub fn transferring(&self) -> bool {
        self.job.as_ref().is_some_and(|j| j.dma)
    }
    pub fn abort(&mut self) {
        if self.transferring() {
            self.job = None;
        }
    }
    pub fn dependency_reset(&mut self) {
        let (mode, message, state, pending) = (self.mode, self.message, self.state, self.pending);
        *self = Self::default();
        if mode == 2 {
            self.mode = 2;
        }
        self.message[..16].copy_from_slice(&message[..16]);
        self.state[..8].copy_from_slice(&state[..8]);
        self.pending = pending;
    }
    pub fn read(&self, off: u64, extended: bool) -> Option<u32> {
        Some(match off {
            0 => self.mode,
            0x18 => (self.legacy() || self.job.is_some()).into(),
            0x40..=0x7c if extended || off <= 0x5c => {
                self.state[(off as usize - 0x40) / 4].swap_bytes()
            }
            0x80..=0xfc if extended || off <= 0xbc => self.message[(off as usize - 0x80) / 4],
            _ if !extended => return None,
            4 => self.suffix,
            8 => self.length,
            12 => self.count,
            0x28 => self.ena.into(),
            0x2c => self.date,
            _ => return None,
        })
    }
    pub fn write(&mut self, off: u64, v: u32, extended: bool) -> bool {
        if self.legacy() {
            return false;
        }
        match off {
            0x24 if extended => self.raw &= v & 1 == 0,
            0x28 if extended => self.ena = v & 1 != 0,
            0x80..=0xfc if (extended || off <= 0xbc) && !self.transferring() => {
                self.message[(off as usize - 0x80) / 4] = v
            }
            _ if self.job.is_some() => return false,
            0 if extended || v & 7 == 2 => self.mode = v & 7,
            0x40..=0x7c if extended || off <= 0x5c => {
                self.state[(off as usize - 0x40) / 4] = v.swap_bytes()
            }
            0x10 | 0x14 if self.mode == 2 => {
                if v & 1 != 0 {
                    let h = if off == 0x10 {
                        SHA256_IV
                    } else {
                        self.state[..8].try_into().unwrap()
                    };
                    self.pending = Some((h, self.message[..16].try_into().unwrap()));
                }
            }
            _ if !extended => return false,
            4 => self.suffix = v,
            8 => self.length = v & 127,
            12 => self.count = v & 63,
            0x2c => self.date = v & 0x3fffffff,
            0x10 | 0x14 | 0x1c | 0x20 => {
                if v & 1 != 0 {
                    let dma = off >= 0x1c;
                    let start = matches!(off, 0x10 | 0x1c);
                    if dma && (self.count == 0 || start && self.mode == 7) {
                        return false;
                    }
                    let mut h = self.state;
                    let mut block = [0; 128];
                    if start {
                        match self.mode {
                            0 => h[..5].copy_from_slice(&sha1::IV),
                            1 => h[..8].copy_from_slice(&[
                                0xc1059ed8, 0x367cd507, 0x3070dd17, 0xf70e5939, 0xffc00b31,
                                0x68581511, 0x64f98fa7, 0xbefa4fa4,
                            ]),
                            2 => h[..8].copy_from_slice(&SHA256_IV),
                            3 => h = lanes(sha512::IV384),
                            4 => h = lanes(sha512::IV),
                            5 => h = lanes(sha512::IV224),
                            6 => h = lanes(sha512::IV256),
                            7 => h = lanes(sha512::IV.map(|v| v ^ 0xa5a5a5a5a5a5a5a5)),
                            _ => unreachable!(),
                        }
                    }
                    if !dma {
                        if self.mode == 7 && start {
                            block[..8].copy_from_slice(b"SHA-512/");
                            block[8..12].copy_from_slice(&self.suffix.to_be_bytes());
                            block[127] = self.length as u8;
                        } else {
                            for (dst, w) in
                                block.as_chunks_mut::<4>().0.iter_mut().zip(self.message)
                            {
                                *dst = w.to_le_bytes();
                            }
                        }
                    }
                    self.job = Some(Job {
                        dma,
                        h,
                        block,
                        filled: if dma { 0 } else { self.size() },
                        left: if dma { self.count } else { 1 },
                        q: if dma { 0 } else { self.latency(false) },
                        error: false,
                    });
                }
            }
            _ => return false,
        }
        true
    }
    pub fn tick(&mut self) {
        if let Some((mut state, message)) = self.pending.take() {
            let mut block = [0; 64];
            for (b, w) in block.as_chunks_mut::<4>().0.iter_mut().zip(message) {
                b.copy_from_slice(&w.to_le_bytes());
            }
            sha256_compress(&mut state, &block);
            self.state[..8].copy_from_slice(&state);
        }
    }
    fn size(&self) -> usize {
        if self.mode < 3 {
            64
        } else {
            128
        }
    }
    fn latency(&self, dma: bool) -> u64 {
        if dma {
            if matches!(self.mode, 1 | 2) {
                384
            } else {
                480
            }
        } else if self.mode < 3 {
            24
        } else {
            48
        }
    }
    pub fn distance(&self) -> Option<u64> {
        self.job.as_ref().map(|j| j.q).filter(|&q| q != 0)
    }
    pub fn elapse(&mut self, q: u64) {
        let Some(j) = self.job.as_mut() else {
            return;
        };
        if j.q == 0 {
            return;
        }
        j.q -= q;
        if j.q != 0 {
            return;
        }
        match self.mode {
            0 => sha1::compress(
                (&mut j.h[..5]).try_into().unwrap(),
                j.block[..64].try_into().unwrap(),
            ),
            1 | 2 => sha256_compress(
                (&mut j.h[..8]).try_into().unwrap(),
                j.block[..64].try_into().unwrap(),
            ),
            _ => {
                let mut h = std::array::from_fn(|i| {
                    u64::from(j.h[i * 2]) << 32 | u64::from(j.h[i * 2 + 1])
                });
                sha512::compress(&mut h, &j.block);
                j.h = lanes(h);
            }
        }
        j.left -= 1;
        j.filled = 0;
        if j.left == 0 {
            self.state = j.h;
            self.raw |= j.dma;
            self.job = None;
        }
    }
    pub fn pump(&mut self, g: &mut Gdma) {
        let size = self.size();
        let delay = self.latency(true);
        let Some(j) = self.job.as_mut() else {
            return;
        };
        if !j.dma || j.error || j.q != 0 {
            return;
        }
        while let Some((b, eof)) = g.pop_tagged(7) {
            j.block[j.filled] = b;
            j.filled += 1;
            if eof != (j.filled == size && j.left == 1) {
                j.error = true;
                return;
            }
            if j.filled == size {
                j.q = delay;
                return;
            }
        }
    }
    pub fn valid(&self) -> bool {
        self.mode < 8
            && self.length < 128
            && self.count < 64
            && self.date < 1 << 30
            && (!self.legacy() || self.mode == 2 && self.job.is_none())
            && self.job.as_ref().is_none_or(|j| {
                let size = self.size();
                j.filled <= size
                    && if j.dma {
                        (1..=self.count).contains(&j.left)
                            && (if j.error {
                                j.q == 0 && j.filled != 0
                            } else if j.filled == size {
                                (1..=self.latency(true)).contains(&j.q)
                            } else {
                                j.q == 0
                            })
                    } else {
                        self.mode != 2
                            && j.left == 1
                            && j.filled == size
                            && !j.error
                            && (1..=self.latency(false)).contains(&j.q)
                    }
            })
    }
}
#[cfg(test)]
impl Sha {
    pub fn corrupt(&mut self, n: usize) {
        match n {
            0 => self.length = 128,
            1 => self.count = 64,
            2 => self.mode = 8,
            3 => self.job.as_mut().unwrap().filled = 129,
            4 => self.job.as_mut().unwrap().left = 0,
            _ => self.job.as_mut().unwrap().q = u64::MAX,
        }
    }
}
