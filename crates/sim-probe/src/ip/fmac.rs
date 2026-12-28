//! Q1.15 FIR and direct-form I IIR. Each due event publishes one result.
use super::access;
use crate::component::*;
use std::collections::VecDeque;
const START: u32 = 1 << 31;
#[derive(Clone, Debug, Default)]
struct Ring {
    cfg: u32,
    head: usize,
    len: usize,
}
impl Ring {
    fn size(&self) -> usize {
        ((self.cfg >> 8) & 255) as usize
    }
    fn addr(&self, n: usize) -> usize {
        ((self.cfg as usize & 255) + (self.head + n) % self.size().max(1)) & 255
    }
    fn threshold(&self) -> usize {
        1 << ((self.cfg >> 24) & 3)
    }
    fn clear(&mut self) {
        self.len = 0;
        self.head = 0;
    }
    fn push(&mut self, ram: &mut [i16; 256], v: i16) {
        ram[self.addr(self.len)] = v;
        self.len += 1;
    }
    fn pop(&mut self) {
        self.len -= 1;
        self.head = (self.head + 1) % self.size().max(1);
    }
}
#[derive(Clone, Debug)]
pub struct Fmac {
    ram: [i16; 256],
    ring: [Ring; 3],
    out: VecDeque<i16>,
    param: u32,
    cr: u32,
    errors: u32,
    on: bool,
    due: Option<u64>,
}
impl Default for Fmac {
    fn default() -> Self {
        Self {
            ram: [0; 256],
            ring: Default::default(),
            out: VecDeque::new(),
            param: 0,
            cr: 0,
            errors: 0,
            on: true,
            due: None,
        }
    }
}
impl Fmac {
    fn func(&self) -> u32 {
        (self.param >> 24) & 127
    }
    fn taps(&self) -> (usize, usize) {
        let p = (self.param & 255) as usize;
        let q = if self.func() == 8 {
            0
        } else {
            ((self.param >> 8) & 255) as usize
        };
        (p, q)
    }
    fn filtering(&self) -> bool {
        self.param & START != 0 && matches!(self.func(), 8 | 9)
    }
    fn full(&self) -> bool {
        let x = &self.ring[0];
        x.size() != 0 && x.size().saturating_sub(x.len) < x.threshold()
    }
    fn empty(&self) -> bool {
        self.out.len() < self.ring[2].threshold()
    }
    fn status(&self) -> u32 {
        self.errors | u32::from(self.empty()) | (u32::from(self.full()) << 1)
    }
    pub fn dma_request(&self, port: u8) -> bool {
        self.on
            && match port {
                0 => self.cr & 256 != 0 && !self.empty(),
                1 => self.cr & 512 != 0 && self.param & START != 0 && !self.full(),
                _ => false,
            }
    }
    pub fn set_clock(&mut self, on: bool, now: u64) {
        if on != self.on {
            if let Some(t) = self.due {
                self.due = Some(if on {
                    now.saturating_add(t)
                } else {
                    t.saturating_sub(now)
                });
            }
            self.on = on;
        }
    }
    fn schedule(&mut self, now: u64) {
        let (p, q) = self.taps();
        if !self.filtering()
            || self.due.is_some()
            || p == 0
            || self.ring[0].len < p
            || self.ring[1].len < p + q
            || self.ring[2].size() <= q + self.out.len()
        {
            return;
        }
        self.due = now.checked_add((p + q + 1) as u64);
    }
    fn command(&mut self, v: u32) {
        self.param = v;
        self.due = None;
        if v & START == 0 {
            return;
        }
        if (1..=3).contains(&self.func()) {
            let i = (self.func() - 1) as usize;
            self.ring[i].clear();
            if i == 2 {
                self.out.clear();
            }
        }
    }
    fn input(&mut self, v: i16) {
        if self.param & START == 0 {
            return;
        }
        let (p, q) = self.taps();
        let (idx, n) = match self.func() {
            1 => (0, p),
            2 => (1, p + q),
            3 => (2, p),
            8 | 9 => (0, 0),
            _ => return,
        };
        let ring = &mut self.ring[idx];
        if ring.len >= ring.size() {
            self.errors |= 256;
            return;
        }
        ring.push(&mut self.ram, v);
        if n != 0 && ring.len == n {
            self.param &= !START;
        }
    }
    fn calculate(&mut self) {
        let (p, q) = self.taps();
        let [x, b, y] = &mut self.ring;
        // Truncate EACH product to 24 bits before adding, not the final dot product.
        let mut sum = 0i64;
        for i in 0..p + q {
            let value = if i < p {
                self.ram[x.addr(p - 1 - i)]
            } else if i - p < y.len {
                self.ram[y.addr(y.len - 1 - (i - p))]
            } else {
                0
            };
            let product = i64::from(value) * i64::from(self.ram[b.addr(i)]);
            let next = sum + (product >> 8);
            sum = next.clamp(-(1 << 25), (1 << 25) - 1);
            if next != sum {
                self.errors |= 1024;
            }
        }
        let code = sum >> (7 - ((self.param >> 16) & 7));
        let result = if self.cr & (1 << 15) != 0 {
            code.clamp(i16::MIN.into(), i16::MAX.into()) as i16
        } else {
            code as i16
        };
        x.pop();
        if q != 0 {
            while y.len >= q {
                y.pop();
            }
            y.push(&mut self.ram, result);
        }
        self.out.push_back(result);
    }
}
impl Timed for Fmac {
    fn next_deadline(&self) -> Option<u64> {
        self.due.filter(|_| self.on)
    }
    fn on_deadline(&mut self) -> Effects {
        if let Some(t) = self.due.take() {
            self.calculate();
            self.schedule(t);
        }
        Effects::default()
    }
}
impl IrqSource for Fmac {
    fn irq_level(&self) -> bool {
        self.on
            && ((self.cr & 1 != 0 && !self.empty())
                || (self.cr & 2 != 0 && !self.full())
                || self.errors & (self.cr << 6) & 0x700 != 0)
    }
}
impl Resettable for Fmac {
    fn reset(&mut self, _: u64) {
        *self = Self {
            on: self.on,
            ..Default::default()
        };
    }
}
impl MmioDevice for Fmac {
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        access::check(o, a, 0x400)?;
        let v = match o & !3 {
            0 | 4 | 8 => self.ring[o as usize / 4].cfg,
            12 => self.param,
            16 => self.cr,
            20 => self.status(),
            28 => u32::from(self.out.front().copied().unwrap_or(0) as u16),
            _ => 0,
        };
        Ok(access::extract(v, o, a.width))
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        let v = self.peek(o, a)?;
        if self.on && o & !3 == 28 {
            if self.out.pop_front().is_none() {
                self.errors |= 512;
            }
            self.schedule(a.position);
        }
        Ok(v)
    }
    fn write(&mut self, o: u32, value: u32, a: Access) -> Result<Effects, AccessError> {
        access::check(o, a, 0x400)?;
        if self.on {
            let v = access::payload(value, o, a.width);
            match o & !3 {
                0 | 4 | 8 if self.param & START == 0 => {
                    let r = &mut self.ring[o as usize / 4];
                    r.cfg = v & 0x0300ffff;
                    r.clear();
                }
                12 => self.command(v),
                16 if v & 65536 != 0 => self.reset(a.position),
                16 => self.cr = v & 0x831f,
                24 => self.input(v as i16),
                _ => {}
            }
            self.schedule(a.position);
        }
        Ok(Effects::default())
    }
    fn access_limitation(&self, o: u32, v: Option<u32>, _: Access) -> Option<AccessLimitation> {
        match o & !3 {
            12 if v.is_some()
                && self.param & START != 0
                && (!matches!(self.func(), 1..=3 | 8 | 9) || self.param & 0xf80000 != 0) =>
            {
                Some(AccessLimitation::BitsNotModeled { bits: self.param })
            }
            0..=28 => None,
            _ => Some(AccessLimitation::RegisterNotModeled),
        }
    }
}
