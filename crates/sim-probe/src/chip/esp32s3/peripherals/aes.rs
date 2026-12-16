//! AES register file and one-block streaming pipeline. The engine never accesses guest RAM.
use super::{
    crypto::aes_block::Key,
    gdma::{Availability, Gdma},
};
pub(in crate::chip::esp32s3) const BASE: u64 = 0x6003_a000;
type Block = [u8; 16];
#[derive(Clone, PartialEq, Default)]
enum Stage {
    #[default]
    Idle,
    Input(usize),
    Compute(u64),
    Output(usize),
    Done,
    ProtocolError,
}
#[derive(Clone, PartialEq)]
pub(in crate::chip::esp32s3) struct Aes {
    key: [u8; 32],
    input: Block,
    output: Block,
    iv: Block,
    block: Block,
    mode: u32,
    stream: u32,
    count: u32,
    left: u32,
    inc128: bool,
    dma: bool,
    ena: bool,
    pending: bool,
    date: u32,
    stage: Stage,
}
impl Default for Aes {
    fn default() -> Self {
        Self {
            key: [0; 32],
            input: [0; 16],
            output: [0; 16],
            iv: [0; 16],
            block: [0; 16],
            mode: 0,
            stream: 0,
            count: 0,
            left: 0,
            inc128: false,
            dma: false,
            ena: false,
            pending: false,
            date: 0x20191210,
            stage: Stage::Idle,
        }
    }
}
impl Aes {
    fn latency(&self) -> u64 {
        (if self.mode & 2 == 0 { 66 } else { 90 })
            * (if self.dma && self.stream == 4 { 16 } else { 1 })
    }
    pub fn irq(&self) -> bool {
        self.ena && self.pending
    }
    pub fn distance(&self) -> Option<u64> {
        if let Stage::Compute(q) = self.stage {
            Some(q)
        } else {
            None
        }
    }
    pub fn transferring(&self) -> bool {
        self.dma && !matches!(self.stage, Stage::Idle | Stage::Done)
    }
    pub fn abort(&mut self) {
        if self.transferring() {
            self.stage = Stage::Idle;
            self.left = 0;
        }
    }
    pub fn read(&self, off: u64) -> Option<u32> {
        let word = |a: &[u8], i: usize| u32::from_le_bytes(a[i..i + 4].try_into().unwrap());
        Some(match off {
            0..=0x1c => word(&self.key, off as usize),
            0x20..=0x2c => word(&self.input, off as usize - 0x20),
            0x30..=0x3c => word(&self.output, off as usize - 0x30),
            0x40 => self.mode,
            0x4c => match self.stage {
                Stage::Idle => 0,
                Stage::Done => 2,
                _ => 1,
            },
            0x50..=0x5c => word(&self.iv, off as usize - 0x50),
            0x90 => self.dma.into(),
            0x94 => self.stream,
            0x98 => self.count,
            0x9c => self.inc128.into(),
            0xb0 => self.ena.into(),
            0xb4 => self.date,
            _ => return None,
        })
    }
    pub fn write(&mut self, off: u64, v: u32) -> bool {
        let bit = v & 1 != 0;
        match off {
            0xac => self.pending &= !bit,
            0xb0 => self.ena = bit,
            0xb8 if !matches!(self.stage, Stage::Idle | Stage::Done) => return false,
            0xb8 => {
                if !bit {
                    self.stage = Stage::Idle;
                }
            }
            _ if self.stage != Stage::Idle => return false,
            0..=0x1c => self.key[off as usize..][..4].copy_from_slice(&v.to_le_bytes()),
            0x20..=0x2c => self.input[off as usize - 0x20..][..4].copy_from_slice(&v.to_le_bytes()),
            0x50..=0x5c => self.iv[off as usize - 0x50..][..4].copy_from_slice(&v.to_le_bytes()),
            0x40 => self.mode = v & 7,
            0x90 => self.dma = bit,
            0x94 => self.stream = v & 7,
            0x98 => self.count = v,
            0x9c => self.inc128 = bit,
            0xb4 => self.date = v & 0x3fffffff,
            0x48 => {
                if bit {
                    if self.mode & 1 != 0 || self.dma && (self.count == 0 || self.stream > 5) {
                        return false;
                    }
                    if self.dma {
                        self.stage = Stage::Input(0);
                        self.left = self.count;
                    } else {
                        self.block = self.input;
                        self.stage = Stage::Compute(self.latency());
                    }
                }
            }
            _ => return false,
        }
        true
    }
    pub fn elapse(&mut self, q: u64) {
        let Stage::Compute(rem) = &mut self.stage else {
            return;
        };
        *rem -= q;
        if *rem != 0 {
            return;
        }
        let key = Key::new(&self.key[..if self.mode & 2 == 0 { 16 } else { 32 }]);
        let decrypt = self.mode & 4 != 0;
        if !self.dma {
            self.output = key.block(self.block, decrypt);
            self.stage = Stage::Idle;
            return;
        }
        let xor = |a: Block, b: Block| std::array::from_fn(|i| a[i] ^ b[i]);
        let data = self.block;
        self.block = match self.stream {
            0 => key.block(data, decrypt),
            1 if decrypt => {
                let b = xor(key.block(data, true), self.iv);
                self.iv = data;
                b
            }
            1 => {
                self.iv = key.block(xor(data, self.iv), false);
                self.iv
            }
            2 => {
                self.iv = key.block(self.iv, false);
                xor(data, self.iv)
            }
            3 => {
                let b = xor(data, key.block(self.iv, false));
                for x in self.iv[if self.inc128 { 0 } else { 12 }..].iter_mut().rev() {
                    *x = x.wrapping_add(1);
                    if *x != 0 {
                        break;
                    }
                }
                b
            }
            4 => std::array::from_fn(|i| {
                let v = key.block(self.iv, false)[0] ^ data[i];
                self.iv.rotate_left(1);
                self.iv[15] = if decrypt { data[i] } else { v };
                v
            }),
            5 => {
                let b = xor(data, key.block(self.iv, false));
                self.iv = if decrypt { data } else { b };
                b
            }
            _ => unreachable!(),
        };
        self.stage = Stage::Output(0);
    }
    pub fn pump(&mut self, g: &mut Gdma) {
        if !self.transferring() {
            return;
        }
        g.arm_aes_rx();
        if let Stage::Output(mut n) = self.stage {
            while n < 16 && matches!(g.available(6, false), Availability::Ready) {
                g.receive(6, self.block[n], n == 15 && self.left == 1);
                n += 1;
            }
            if n < 16 {
                g.missed_rx(6);
                self.stage = Stage::Output(n);
                return;
            }
            self.left -= 1;
            if self.left == 0 {
                self.stage = Stage::Done;
                self.pending = true;
                return;
            }
            self.stage = Stage::Input(0);
        }
        if let Stage::Input(mut n) = self.stage {
            while let Some((b, eof)) = g.pop_tagged(6) {
                self.block[n] = b;
                n += 1;
                if eof || n == 16 {
                    self.stage = if eof == (self.left == 1) {
                        self.block[n..].fill(0);
                        Stage::Compute(self.latency())
                    } else {
                        Stage::ProtocolError
                    };
                    return;
                }
            }
            self.stage = Stage::Input(n);
        }
    }
    pub fn valid(&self) -> bool {
        self.mode < 8
            && self.stream < 8
            && self.date < 1 << 30
            // CBC and both feedback widths retain the last ciphertext in IV.
            && (!matches!(self.stage, Stage::Done | Stage::Output(_))
                || !matches!(self.stream, 1 | 4 | 5)
                || self.mode & 4 != 0 || self.iv == self.block)
            && match self.stage {
                Stage::Idle => self.left == 0,
                Stage::Done => {
                    self.dma
                        && self.left == 0
                        && self.count != 0
                        && self.stream < 6
                        && self.mode & 1 == 0
                }
                _ => {
                    self.mode & 1 == 0
                        && (!self.dma || self.stream < 6 && (1..=self.count).contains(&self.left))
                        // CBC and both feedback widths retain the last ciphertext in IV.
            && (!matches!(self.stage, Stage::Done | Stage::Output(_))
                || !matches!(self.stream, 1 | 4 | 5)
                || self.mode & 4 != 0 || self.iv == self.block)
            && match self.stage {
                            Stage::Compute(q) => {
                                (1..=self.latency()).contains(&q) && (self.dma || self.left == 0)
                            }
                            Stage::Input(n) | Stage::Output(n) => self.dma && n < 16,
                            Stage::ProtocolError => self.dma,
                            _ => false,
                        }
                }
            }
    }
}
#[cfg(test)]
impl Aes {
    pub fn corrupt(&mut self, n: usize) {
        match n {
            0 => self.mode = 8,
            1 => self.stage = Stage::Output(17),
            _ => self.left = u32::MAX,
        }
    }
}
