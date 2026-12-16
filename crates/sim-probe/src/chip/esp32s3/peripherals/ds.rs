//! Private DS datapath. The encrypted parameter image is one CBC stream;
//! the private engines never touch public AES, SHA or MPI register banks.
use super::{
    crypto::{
        aes_block::Key,
        limbs::{mont, Bank},
    },
    efuse::Keys,
    hmac::Grant,
};
use crate::adapters::json::{sha256_compress, SHA256_IV};
pub(in crate::chip::esp32s3) const BASE: u64 = 0x6003d000;
const DATE: u32 = 0x20191217;
const VERIFY_TIME: u64 = 99 * 90 + 25 * 384;
fn rsa_time(n: usize) -> u64 {
    let n = n as u64;
    (3 + 64 * n) * 6 * (n * n + 2 * n + 2)
}
#[derive(Clone, PartialEq, Eq)]
struct Operands {
    n: usize,
    check: u32,
    y: Bank,
    m: Bank,
    rb: Bank,
    prime: u32,
}
impl Drop for Operands {
    fn drop(&mut self) {
        self.y.fill(0);
        self.m.fill(0);
        self.rb.fill(0);
        self.prime = 0;
        std::hint::black_box(self);
    }
}
impl Operands {
    fn sign(&self, x: &Bank) -> Bank {
        let mut one = [0; 128];
        one[0] = 1;
        if self.m[..self.n] == one[..self.n] {
            return [0; 128];
        }
        let mul = |a: &Bank, b: &Bank| mont(a, b, &self.m, self.prime, self.n);
        let mut base = mul(x, &self.rb);
        let mut acc = mul(&one, &self.rb);
        for &word in self.y[..self.n].iter().rev() {
            for i in (0..32).rev() {
                acc = mul(&acc, &acc);
                if word >> i & 1 != 0 {
                    acc = mul(&acc, &base)
                }
            }
        }
        let result = mul(&acc, &one);
        base.fill(0);
        acc.fill(0);
        std::hint::black_box((&mut base, &mut acc));
        result
    }
}
enum Verified {
    BadDigest(u32),
    Malformed,
    Good(Box<Operands>),
}
#[derive(Clone, PartialEq, Eq)]
enum Phase {
    Idle,
    Wait,
    Acquire,
    Ready,
    Verify,
    Rsa(Box<Operands>),
    Done(u32),
    Rejected,
    Finish,
}
use Phase::*;
#[derive(Clone, PartialEq, Eq)]
pub(in crate::chip::esp32s3) struct Ds {
    phase: Phase,
    date: u32,
    pub remaining: u64,
    grant: Option<Grant>,
    c: [u8; 1584],
    iv: [u8; 16],
    x: Bank,
    z: Bank,
}
impl Default for Ds {
    fn default() -> Self {
        Self {
            phase: Idle,
            date: DATE,
            remaining: 0,
            grant: None,
            c: [0; 1584],
            iv: [0; 16],
            x: [0; 128],
            z: [0; 128],
        }
    }
}
impl Drop for Ds {
    fn drop(&mut self) {
        self.c.fill(0);
        self.iv.fill(0);
        self.x.fill(0);
        self.z.fill(0);
        std::hint::black_box(self);
    }
}
impl Ds {
    pub fn computing(&self) -> bool {
        matches!(self.phase, Verify | Rsa(_))
    }
    pub fn waiting(&self) -> bool {
        self.phase == Wait
    }
    pub fn handoff(&mut self, grant: &Grant) {
        if self.waiting() {
            self.grant = Some(grant.clone());
            self.phase = Acquire;
            self.remaining = 24;
        }
    }
    pub fn read(d: Option<&Self>, off: u64, activated: bool) -> Option<u32> {
        match off {
            0xa00..=0xbfc if off.is_multiple_of(4) => {
                if d.is_some_and(|s| s.phase == Rejected) {
                    None
                } else {
                    Some(d.map_or(0, |s| s.z[(off as usize - 0xa00) / 4]))
                }
            }
            0xe0c => Some(u32::from(
                d.is_some_and(|s| s.waiting() || s.remaining != 0),
            )),
            0xe10 => Some(u32::from(activated && d.is_some_and(Self::waiting))),
            0xe14 if d.is_some_and(|s| s.phase == Rejected) => None,
            0xe14 => Some(
                d.and_then(|s| {
                    if let Done(check) = s.phase {
                        Some(check)
                    } else {
                        None
                    }
                })
                .unwrap_or(0),
            ),
            0xe20 => Some(d.map_or(DATE, |s| s.date)),
            _ => None,
        }
    }
    fn clear(&mut self) {
        let date = self.date;
        *self = Default::default();
        self.date = date;
    }
    pub fn write(&mut self, off: u64, v: u32) -> bool {
        match off {
            0xe00 | 0xe04 | 0xe08 if v & 1 == 0 => (),
            0xe00 if matches!(self.phase, Idle | Done(_) | Rejected) => {
                self.clear();
                self.phase = Wait;
            }
            0xe04 if self.phase == Ready => {
                self.phase = Verify;
                self.remaining = VERIFY_TIME;
            }
            0xe08 => {
                self.clear();
                self.phase = Finish;
                self.remaining = 24;
            }
            0xe20 => self.date = v & 0x3fffffff,
            0..=0x62c if self.phase == Ready && off.is_multiple_of(4) => {
                self.c[off as usize..][..4].copy_from_slice(&v.to_le_bytes())
            }
            0x630..=0x63c if self.phase == Ready && off.is_multiple_of(4) => {
                self.iv[(off - 0x630) as usize..][..4].copy_from_slice(&v.to_le_bytes())
            }
            0x800..=0x9fc if self.phase == Ready && off.is_multiple_of(4) => {
                self.x[(off as usize - 0x800) / 4] = v
            }
            _ => return false,
        }
        true
    }
    fn verify(&self) -> Verified {
        let mut aes = Key::new(&self.grant.as_ref().unwrap().key);
        let mut p = [0u8; 1584];
        let mut prev = self.iv;
        for (c, b) in self
            .c
            .as_chunks::<16>()
            .0
            .iter()
            .zip(p.as_chunks_mut::<16>().0)
        {
            let mut plain = aes.block(*c, true);
            for i in 0..16 {
                b[i] = plain[i] ^ prev[i];
            }
            plain.fill(0);
            std::hint::black_box(&mut plain);
            prev = *c;
        }
        aes.clear();
        let mut h = SHA256_IV;
        for block in p[..1536].as_chunks::<64>().0 {
            sha256_compress(&mut h, block);
        }
        let mut last = [0; 64];
        last[..8].copy_from_slice(&p[1568..1576]);
        last[8..24].copy_from_slice(&self.iv);
        last[24] = 0x80;
        last[56..].copy_from_slice(&(1560u64 * 8).to_be_bytes());
        sha256_compress(&mut h, &last);
        let bad_md = h
            .iter()
            .zip(p[1536..1568].as_chunks::<4>().0)
            .any(|(a, b)| a.to_be_bytes() != *b);
        let check = u32::from(bad_md) | (u32::from(p[1576..] != [8; 8]) << 1);
        let word = |i: usize| u32::from_le_bytes(p[i..i + 4].try_into().unwrap());
        let l = word(1572);
        let prime = word(1568);
        let result = if bad_md {
            Verified::BadDigest(check)
        } else if l >= 128 {
            Verified::Malformed
        } else {
            let n = l as usize + 1;
            let bank = |off| std::array::from_fn(|i| if i < n { word(off + 4 * i) } else { 0 });
            let operands = Box::new(Operands {
                n,
                check,
                y: bank(0),
                m: bank(512),
                rb: bank(1024),
                prime,
            });
            if operands.m[0].wrapping_mul(prime) != u32::MAX
                || operands.rb[..n]
                    .iter()
                    .rev()
                    .cmp(operands.m[..n].iter().rev())
                    .is_ge()
            {
                Verified::Malformed
            } else {
                Verified::Good(operands)
            }
        };
        p.fill(0);
        last.fill(0);
        h.fill(0);
        std::hint::black_box((&mut p, &mut last, &mut h));
        result
    }
    pub fn advance(&mut self, q: u64) {
        if self.remaining == 0 {
            return;
        }
        self.remaining -= q;
        if self.remaining != 0 {
            return;
        }
        #[cfg(test)]
        crate::chip::esp32s3::p8_idle_controls::work(72);
        self.phase = match &self.phase {
            Acquire => Ready,
            Finish => Idle,
            Verify => match self.verify() {
                Verified::BadDigest(c) => Done(c),
                Verified::Malformed => Rejected,
                Verified::Good(p) => {
                    self.remaining = rsa_time(p.n);
                    Rsa(p)
                }
            },
            Rsa(p) => {
                self.z = p.sign(&self.x);
                Done(p.check)
            }
            _ => unreachable!(),
        };
    }
    pub fn valid(&self, keys: Option<&Keys>) -> bool {
        let accepted = matches!(
            self.phase,
            Acquire | Ready | Verify | Rsa(_) | Done(_) | Rejected
        );
        if self.date >> 30 != 0
            || accepted != self.grant.is_some()
            || self.grant.as_ref().is_some_and(|g| !g.valid(keys))
        {
            return false;
        }
        let latency = match &self.phase {
            Acquire | Finish => 24,
            Verify => VERIFY_TIME,
            Rsa(p) if (1..=128).contains(&p.n) => rsa_time(p.n),
            Rsa(_) => return false,
            _ => 0,
        };
        if self.remaining > latency || (latency != 0) != (self.remaining != 0) {
            return false;
        }
        if !matches!(self.phase, Done(0 | 2)) && self.z != [0; 128] {
            return false;
        }
        match &self.phase {
            Idle | Wait | Acquire | Finish => {
                self.c == [0; 1584] && self.iv == [0; 16] && self.x == [0; 128]
            }
            Rsa(expected) => matches!(self.verify(),Verified::Good(p) if p==*expected),
            Done(c) => match self.verify() {
                Verified::Good(p) => p.check == *c && p.sign(&self.x) == self.z,
                Verified::BadDigest(k) => k == *c,
                Verified::Malformed => false,
            },
            Rejected => matches!(self.verify(), Verified::Malformed),
            Ready | Verify => true,
        }
    }
}

#[cfg(test)]
impl Ds {
    pub fn corrupt(&mut self, field: usize) {
        match field {
            0 => self.remaining = 0,
            1 => self.remaining = u64::MAX,
            2 => self.grant = None,
            3 => self.z[127] ^= 1,
            4 => self.c[1583] ^= 1,
            5 => {
                if let Rsa(p) = &mut self.phase {
                    p.n = 129;
                } else {
                    panic!()
                }
            }
            6 => {
                if let Rsa(p) = &mut self.phase {
                    p.check ^= 2;
                } else {
                    panic!()
                }
            }
            7 => self.phase = Done(1),
            _ => self.x[0] ^= 1,
        }
    }
}
