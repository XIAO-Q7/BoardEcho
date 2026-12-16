//! Timed MPI accelerator. Operand banks are locked during computation; the
//! exponent scan width, including SEARCH_POS, is latched at the launch edge.
use super::crypto::limbs::{self, Bank};
pub(in crate::chip::esp32s3) const BASE: u64 = 0x6003_c000;
#[derive(Clone, Copy, PartialEq)]
enum Op {
    Exp,
    ModMult,
    Mult,
}
#[derive(Clone, PartialEq)]
struct Job {
    op: Op,
    bits: usize,
    n: usize,
    search: bool,
    ct: bool,
    prime: u32,
    operands: Box<[Bank; 4]>,
    left: u64,
}
#[derive(Clone, PartialEq)]
pub(in crate::chip::esp32s3) struct Rsa {
    m: Bank,
    z: Bank,
    y: Bank,
    x: Bank,
    prime: u32,
    mode: u32,
    ct: bool,
    search: bool,
    pos: u32,
    ena: bool,
    pending: bool,
    date: u32,
    clean_q: u64,
    job: Option<Job>,
}
impl Default for Rsa {
    fn default() -> Self {
        Self {
            m: [0; 128],
            z: [0; 128],
            y: [0; 128],
            x: [0; 128],
            prime: 0,
            mode: 0,
            ct: true,
            search: false,
            pos: 0,
            ena: true,
            pending: false,
            date: 0x20190425,
            clean_q: 624,
            job: None,
        }
    }
}
impl Rsa {
    pub fn computing(&self) -> bool {
        self.job.is_some()
    }
    pub fn distance(&self) -> Option<u64> {
        if self.clean_q != 0 {
            Some(self.clean_q)
        } else {
            self.job.as_ref().map(|j| j.left)
        }
    }
    pub fn irq(&self) -> bool {
        self.pending && self.ena
    }
    pub fn read(&self, off: u64, powered: bool) -> Option<u32> {
        let clean = powered && self.clean_q == 0;
        Some(match off {
            0x200..=0x3fc if clean => self.z[(off as usize - 0x200) / 4],
            0x800 => self.prime,
            0x804 => self.mode,
            0x808 => clean.into(),
            0x818 => (clean && self.job.is_none()).into(),
            0x820 => self.ct.into(),
            0x824 => self.search.into(),
            0x828 => self.pos,
            0x82c => self.ena.into(),
            0x830 => self.date,
            _ => return None,
        })
    }
    pub fn write(&mut self, off: u64, v: u32, powered: bool) -> bool {
        let idle = self.job.is_none();
        let bit = v & 1 != 0;
        match off {
            0x81c => self.pending &= !bit,
            0x82c => self.ena = bit,
            0x824 => self.search = bit,
            _ if !idle => return false,
            0..=0x7fc if powered && self.clean_q == 0 => {
                let bank = match off / 512 {
                    0 => &mut self.m,
                    1 => &mut self.z,
                    2 => &mut self.y,
                    _ => &mut self.x,
                };
                bank[(off as usize % 512) / 4] = v;
            }
            0x800 => self.prime = v,
            0x804 => self.mode = v & 127,
            0x820 => self.ct = bit,
            0x828 => self.pos = v & 4095,
            0x830 => self.date = v & 0x3fffffff,
            0x80c | 0x810 | 0x814 if powered && self.clean_q == 0 => {
                if bit {
                    let op = match off {
                        0x80c => Op::Exp,
                        0x810 => Op::ModMult,
                        _ => Op::Mult,
                    };
                    let n = self.mode as usize + 1;
                    let bits = if op == Op::Exp {
                        if self.search {
                            self.pos as usize + 1
                        } else {
                            32 * n
                        }
                    } else {
                        0
                    };
                    if !self.operands_valid(op, bits) {
                        return false;
                    }
                    self.job = Some(Job {
                        op,
                        bits,
                        n,
                        search: self.search,
                        ct: self.ct,
                        prime: self.prime,
                        operands: Box::new([self.m, self.z, self.y, self.x]),
                        left: self.latency(op, bits),
                    });
                }
            }
            _ => return false,
        }
        true
    }
    fn operands_valid(&self, op: Op, bits: usize) -> bool {
        let n = self.mode as usize + 1;
        if op == Op::Mult {
            return n.is_multiple_of(2) && bits == 0;
        }
        self.m[0].wrapping_mul(self.prime) == u32::MAX
            && (self.z[..n]
                .iter()
                .rev()
                .cmp(self.m[..n].iter().rev())
                .is_lt()
                || self.m[0] == 1 && self.m[1..n].iter().all(|&x| x == 0))
            && if op == Op::Exp {
                (1..=32 * n).contains(&bits)
            } else {
                bits == 0
            }
    }
    fn latency(&self, op: Op, bits: usize) -> u64 {
        let n = u64::from(self.mode) + 1;
        let l = 6 * (n * n + 2 * n + 2);
        match op {
            Op::Mult => {
                let n = n / 2;
                6 * (n * n + n + 1)
            }
            Op::ModMult => 2 * l,
            Op::Exp => {
                let multiplies = if self.ct {
                    bits
                } else {
                    (0..bits)
                        .filter(|i| self.y[i / 32] >> (i % 32) & 1 != 0)
                        .count()
                };
                (3 + bits + multiplies) as u64 * l
            }
        }
    }
    pub fn elapse(&mut self, q: u64) {
        if self.clean_q != 0 {
            self.clean_q -= q;
            return;
        }
        let Some(job) = self.job.as_mut() else {
            return;
        };
        job.left -= q;
        if job.left != 0 {
            return;
        }
        let Job {
            op,
            bits,
            n,
            prime,
            operands,
            ..
        } = self.job.take().unwrap();
        let [m, rr, y, x] = operands.as_ref();
        if op == Op::Mult {
            let (lo, hi) = rr[..n].split_at(n / 2);
            let mut out = [0; 128];
            limbs::product(&mut out[..n], &x[..lo.len()], hi);
            self.z[..n].copy_from_slice(&out[..n]);
        } else if m[0] == 1 && m[1..n].iter().all(|&x| x == 0) {
            self.z[..n].fill(0);
            if op == Op::Exp {
                self.x[..n].fill(0);
            }
        } else {
            let mont = |a: &Bank, b: &Bank| limbs::mont(a, b, m, prime, n);
            let base = mont(x, rr);
            let result = if op == Op::ModMult {
                mont(&base, y)
            } else {
                let mut one = [0; 128];
                one[0] = 1;
                let mut acc = mont(&one, rr);
                for i in (0..bits).rev() {
                    acc = mont(&acc, &acc);
                    if y[i / 32] >> (i % 32) & 1 != 0 {
                        acc = mont(&acc, &base);
                    }
                }
                self.x[..n].copy_from_slice(&base[..n]);
                mont(&acc, &one)
            };
            self.z[..n].copy_from_slice(&result[..n]);
        }
        self.pending = true;
    }
    pub fn valid(&self) -> bool {
        self.mode < 128
            && self.pos < 4096
            && self.date < 1 << 30
            && self.clean_q <= 624
            && (self.clean_q == 0
                || !self.pending
                    && [&self.x, &self.y, &self.z, &self.m]
                        .iter()
                        .all(|bank| bank.iter().all(|word| *word == 0)))
            && self.job.as_ref().is_none_or(|j| {
                self.clean_q == 0
                    && j.n == self.mode as usize + 1
                    && j.ct == self.ct
                    && j.prime == self.prime
                    && j.operands.as_ref() == &[self.m, self.z, self.y, self.x]
                    && (j.op != Op::Exp
                        || j.bits
                            == if j.search {
                                self.pos as usize + 1
                            } else {
                                32 * j.n
                            })
                    && self.operands_valid(j.op, j.bits)
                    && (1..=self.latency(j.op, j.bits)).contains(&j.left)
            })
    }
}
#[cfg(test)]
impl Rsa {
    pub fn corrupt(&mut self, n: usize) {
        match n {
            0 => self.mode = 128,
            1 => self.clean_q = 625,
            2 => self.pos = 4096,
            3 => self.job.as_mut().unwrap().n = 129,
            4 => self.job.as_mut().unwrap().bits = 4097,
            5 => self.job.as_mut().unwrap().left = 0,
            6 => self.job.as_mut().unwrap().operands[0][0] ^= 1,
            _ => self.clean_q = 1,
        }
    }
}
