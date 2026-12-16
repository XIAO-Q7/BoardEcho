//! ESP32-S3 HMAC. The message and chaining state have constant size. Nothing
//! advances on a register read; the event scheduler commits each compression.
use super::efuse::{EfuseKey, Keys};
use crate::adapters::json::{sha256_compress as compress, SHA256_IV};
pub(in crate::chip::esp32s3) const BASE: u64 = 0x6003e000;
const DATE: u32 = 0x20190402;
type State = [u32; 8];
fn pad_state(key: &[u8; 32], byte: u8) -> State {
    let mut pad = [byte; 64];
    for (dst, k) in pad.iter_mut().zip(key) {
        *dst ^= k;
    }
    let mut state = SHA256_IV;
    compress(&mut state, &pad);
    pad.fill(0);
    std::hint::black_box(&mut pad);
    state
}
fn finish32(mut state: State, msg: &[u8; 32]) -> [u8; 32] {
    let mut block = [0; 64];
    block[..32].copy_from_slice(msg);
    block[32] = 0x80;
    block[56..].copy_from_slice(&768u64.to_be_bytes());
    compress(&mut state, &block);
    bytes(state)
}
fn bytes(state: State) -> [u8; 32] {
    std::array::from_fn(|i| state[i / 4].to_be_bytes()[i % 4])
}
pub(super) fn derive(key: &[u8; 32], byte: u8) -> [u8; 32] {
    finish32(
        pad_state(key, 0x5c),
        &finish32(pad_state(key, 0x36), &[byte; 32]),
    )
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Idle,
    Start,
    Config,
    Setup,
    Error,
    Ready,
    Block,
    Continue,
    FinalBlock,
    End,
    Outer,
    Result,
    Down,
}
use Phase::*;
#[derive(Clone, PartialEq, Eq)]
pub(in crate::chip::esp32s3) struct Grant {
    pub slot: u8,
    pub key: [u8; 32],
}
impl Grant {
    pub fn valid(&self, keys: Option<&Keys>) -> bool {
        keys.and_then(|k| k.get(self.slot))
            .is_some_and(|k| matches!(k.purpose, 5 | 7) && derive(&k.key, 255) == self.key)
    }
}
impl Drop for Grant {
    fn drop(&mut self) {
        self.key.fill(0);
        std::hint::black_box(&mut self.key);
    }
}
#[derive(Clone, PartialEq, Eq)]
pub(in crate::chip::esp32s3) struct Hmac {
    date: u32,
    phase: Phase,
    pub remaining: u64,
    purpose: u8,
    slot: u8,
    block: [u8; 64],
    inner: State,
    outer: State,
    count: u64,
    padded: bool,
    result: [u8; 32],
    pub ds: Option<Grant>,
    jtag: Option<[u8; 32]>,
}
impl Default for Hmac {
    fn default() -> Self {
        Self {
            date: DATE,
            phase: Idle,
            remaining: 0,
            purpose: 0,
            slot: 0,
            block: [0; 64],
            inner: [0; 8],
            outer: [0; 8],
            count: 0,
            padded: false,
            result: [0; 32],
            ds: None,
            jtag: None,
        }
    }
}
impl Drop for Hmac {
    fn drop(&mut self) {
        self.block.fill(0);
        self.inner.fill(0);
        self.outer.fill(0);
        self.result.fill(0);
        if let Some(k) = &mut self.jtag {
            k.fill(0);
        }
        std::hint::black_box(self);
    }
}
impl Hmac {
    pub fn active(&self) -> bool {
        self.phase != Idle
    }
    fn selected<'a>(&self, keys: Option<&'a Keys>) -> Option<&'a EfuseKey> {
        keys?.get(self.slot).filter(|k| {
            matches!(
                (self.purpose, k.purpose),
                (8, 8) | (7, 5 | 7) | (6, 5 | 6) | (5, 5)
            )
        })
    }
    fn latency(&self, keys: Option<&Keys>) -> u64 {
        match self.phase {
            Start => 6,
            Setup => {
                if self.selected(keys).is_none() {
                    6
                } else {
                    6 + 384
                        * match self.purpose {
                            8 => 2,
                            5 => 6,
                            _ => 4,
                        }
                }
            }
            Block | Outer => 384,
            FinalBlock | End => 768,
            _ => 0,
        }
    }
    pub fn read(h: Option<&Self>, off: u64) -> Option<u32> {
        match off {
            0x68 => Some(u32::from(h.is_some_and(|s| s.phase == Error))),
            0x6c => Some(u32::from(h.is_some_and(|s| s.remaining != 0))),
            0xc0..=0xdc if off.is_multiple_of(4) => {
                Some(h.filter(|s| s.phase == Result).map_or(0, |s| {
                    u32::from_le_bytes(s.result[(off - 0xc0) as usize..][..4].try_into().unwrap())
                }))
            }
            0x1fc => Some(h.map_or(DATE, |s| s.date)),
            _ => None,
        }
    }
    fn clear(&mut self) {
        let date = self.date;
        *self = Self::default();
        self.date = date;
    }
    pub fn write(&mut self, off: u64, v: u32, keys: Option<&Keys>) -> bool {
        match off {
            0x1fc => self.date = v & 0x3fffffff,
            0x44 if self.phase == Config => self.purpose = (v & 15) as u8,
            0x48 if self.phase == Config => self.slot = (v & 7) as u8,
            0x80..=0xbc if off.is_multiple_of(4) && self.phase == Ready => {
                self.block[(off - 0x80) as usize..][..4].copy_from_slice(&v.to_le_bytes())
            }
            0xf8 | 0xfc => (),
            0x40 | 0x4c | 0x50 | 0x54 | 0x58 | 0x5c | 0x60 | 0x64 | 0xf0 | 0xf4
                if v & 1 == 0 && !(off == 0x5c && v == 2) => {}
            0x5c => self.clear(),
            0x60 => {
                if let Some(k) = &mut self.jtag {
                    k.fill(0);
                }
                self.jtag = None
            }
            0x64 => self.ds = None,
            0x40 => {
                self.clear();
                self.phase = Start;
                self.remaining = 6;
            }
            0x54 if matches!(self.phase, Continue | Ready) && !self.padded => self.phase = Ready,
            0xf0 if matches!(self.phase, Continue | Ready) && !self.padded => {
                self.phase = Ready;
                self.padded = true;
            }
            _ => {
                self.phase = match (off, self.phase) {
                    (0x4c, Config) => Setup,
                    (0x50, Ready) if self.padded => FinalBlock,
                    (0x50, Ready) => Block,
                    (0x58, Continue) => End,
                    (0xf4, Continue) if self.count == 1 => Outer,
                    _ => return false,
                };
                self.padded = false;
                self.remaining = self.latency(keys);
            }
        }
        true
    }
    pub fn advance(&mut self, q: u64, keys: Option<&Keys>) {
        if self.remaining == 0 {
            return;
        }
        self.remaining -= q;
        if self.remaining != 0 {
            return;
        }
        #[cfg(test)]
        crate::chip::esp32s3::p8_idle_controls::work(72);
        match self.phase {
            Start => self.phase = Config,
            Setup => {
                if let Some(k) = self.selected(keys) {
                    if self.purpose == 8 {
                        self.inner = pad_state(&k.key, 0x36);
                        self.outer = pad_state(&k.key, 0x5c);
                        self.phase = Ready;
                    } else {
                        if matches!(self.purpose, 5 | 7) {
                            self.ds = Some(Grant {
                                slot: self.slot,
                                key: derive(&k.key, 255),
                            });
                        }
                        if matches!(self.purpose, 5 | 6) {
                            self.jtag = Some(derive(&k.key, 0));
                        }
                        self.phase = Down;
                    }
                } else {
                    self.phase = Error
                }
            }
            Block | FinalBlock | End | Outer => {
                if self.phase == End {
                    self.block = [0; 64];
                    self.block[0] = 0x80;
                    self.block[56..].copy_from_slice(
                        &self.count.wrapping_add(1).wrapping_mul(512).to_be_bytes(),
                    );
                }
                if self.phase != Outer {
                    compress(&mut self.inner, &self.block);
                    self.count = self.count.wrapping_add(1);
                    self.block.fill(0);
                }
                if self.phase == Block {
                    self.phase = Continue;
                } else {
                    self.result = finish32(self.outer, &bytes(self.inner));
                    self.phase = Result;
                }
            }
            _ => unreachable!(),
        }
    }
    pub fn valid(&self, keys: Option<&Keys>, now: u64) -> bool {
        let t = self.latency(keys);
        if self.date >> 30 != 0
            || self.slot > 7
            || self.purpose > 15
            || self.remaining > t
            || (t != 0) != (self.remaining != 0)
        {
            return false;
        }
        let up = matches!(
            self.phase,
            Ready | Block | Continue | FinalBlock | End | Outer | Result
        );
        if up {
            let Some(k) = self.selected(keys) else {
                return false;
            };
            if self.purpose != 8
                || self.outer != pad_state(&k.key, 0x5c)
                || self.count > now / 384
                || self.count == 0 && self.inner != pad_state(&k.key, 0x36)
            {
                return false;
            }
        } else if self.inner != [0; 8] || self.outer != [0; 8] || self.count != 0 {
            return false;
        }
        if self.phase == Error && self.selected(keys).is_some()
            || self.phase == Down && (self.purpose == 8 || self.selected(keys).is_none())
        {
            return false;
        }
        (self.phase == Ready || !self.padded)
            && (!matches!(self.phase, Idle | Start) || self.slot == 0 && self.purpose == 0)
            && (matches!(self.phase, Ready | Block | FinalBlock) || self.block == [0; 64])
            && (!matches!(self.phase, Continue | End | Result) || self.count != 0)
            && (self.phase != Outer || self.count == 1)
            && self.result
                == if self.phase == Result {
                    finish32(self.outer, &bytes(self.inner))
                } else {
                    [0; 32]
                }
            && self.ds.as_ref().is_none_or(|g| {
                self.phase == Down
                    && matches!(self.purpose, 5 | 7)
                    && g.slot == self.slot
                    && g.valid(keys)
            })
            && self.jtag.as_ref().is_none_or(|j| {
                self.phase == Down
                    && matches!(self.purpose, 5 | 6)
                    && self.selected(keys).is_some_and(|k| derive(&k.key, 0) == *j)
            })
    }
}

#[cfg(test)]
impl Hmac {
    pub fn corrupt(&mut self, field: usize) {
        match field {
            0 => self.remaining = 0,
            1 => self.remaining = u64::MAX,
            2 => self.slot = 6,
            3 => self.purpose = 8,
            4 => self.result[0] ^= 1,
            5 => self.ds.as_mut().unwrap().key[0] ^= 1,
            6 => self.phase = Result,
            _ => self.date ^= 1 << 31,
        }
    }
}
