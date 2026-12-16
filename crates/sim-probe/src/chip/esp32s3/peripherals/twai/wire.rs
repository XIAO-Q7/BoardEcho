//! A cursor counts *destuffed* bits from SOF. The same cursor drives the
//! transmitter and the independent decoder of the sampled pad, so arbitration
//! loss needs no restart or reconstruction of the already received prefix.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub(crate) struct Frame {
    pub id: u32,
    pub ext: bool,
    pub rtr: bool,
    pub dlc: u8,
    pub data: [u8; 8],
}
impl Frame {
    pub fn bytes(self) -> usize {
        if self.rtr {
            0
        } else {
            self.dlc.min(8) as usize
        }
    }
    pub fn record(self) -> ([u8; 13], usize) {
        let mut r = [0; 13];
        r[0] = (u8::from(self.ext) << 7) | (u8::from(self.rtr) << 6) | self.dlc;
        let h = if self.ext {
            r[1..5].copy_from_slice(&((self.id << 3) | u32::from(self.rtr) << 2).to_be_bytes());
            5
        } else {
            r[1..3].copy_from_slice(
                &(((self.id as u16) << 5) | u16::from(self.rtr) << 4).to_be_bytes(),
            );
            3
        };
        r[h..h + self.bytes()].copy_from_slice(&self.data[..self.bytes()]);
        (r, h + self.bytes())
    }
    pub fn from_stage(r: &[u8; 13]) -> Self {
        let ext = r[0] & 128 != 0;
        let mut f = Self {
            ext,
            rtr: r[0] & 64 != 0,
            dlc: r[0] & 15,
            id: if ext {
                u32::from_be_bytes(r[1..5].try_into().unwrap()) >> 3
            } else {
                u32::from(u16::from_be_bytes([r[1], r[2]]) >> 5)
            },
            ..Self::default()
        };
        let h = if ext { 5 } else { 3 };
        let n = f.bytes();
        f.data[..n].copy_from_slice(&r[h..h + n]);
        f
    }
    fn header(self) -> u8 {
        if self.ext {
            39
        } else {
            19
        }
    }
    fn crc_start(self) -> u8 {
        self.header() + 8 * self.bytes() as u8
    }
    pub fn accepts(self, regs: &[u8; 8], single: bool) -> bool {
        let code = u32::from_be_bytes(regs[..4].try_into().unwrap());
        let care = !u32::from_be_bytes(regs[4..].try_into().unwrap());
        let matches = |key, used| (key ^ code) & care & used == 0;
        if self.ext {
            if single {
                matches((self.id << 3) | (u32::from(self.rtr) << 2), !3u32)
            } else {
                let hi = self.id >> 13;
                matches(hi << 16, 0xffff0000) || matches(hi, 0xffff)
            }
        } else {
            let id = self.id << 21 | u32::from(self.rtr) << 20;
            let d = u32::from(self.data[0]);
            if single {
                matches(
                    id | d << 8 | u32::from(self.data[1]),
                    0xfff00000
                        | if self.bytes() >= 1 { 0xff00 } else { 0 }
                        | if self.bytes() >= 2 { 255 } else { 0 },
                )
            } else {
                matches(
                    id | (d >> 4) << 16 | d & 15,
                    0xfff00000 | if self.bytes() > 0 { 0xf000f } else { 0 },
                ) || matches(id >> 16, 0xfff0)
            }
        }
    }
}
const fn crc_bit(crc: u16, bit: bool) -> u16 {
    (crc << 1) & 0x7fff ^ if ((crc >> 14) != 0) ^ bit { 0x4599 } else { 0 }
}
#[derive(Clone, PartialEq, Debug, Default)]
pub(crate) struct Wire {
    pub frame: Frame,
    pub pos: u8,
    // At pos 12 we do not yet know whether this bit is RTR or SRR.
    pub srtr: bool,
    pub crc: u16,
    received: u16,
    last: bool,
    run: u8,
    pub stuff: bool,
    pub trailer: u8, // 0 stuffed region, 1 CRC delimiter, 2 ACK ... 10 EOF7
}
impl Wire {
    pub fn segment(&self) -> u8 {
        if self.trailer != 0 {
            return match self.trailer {
                1 => 24,
                2 => 25,
                3 => 27,
                _ => 26,
            };
        }
        match self.pos {
            0 => 3,
            1..=8 => 2,
            9..=11 => 6,
            12 => 4,
            13 => 5,
            14..=18 if self.frame.ext => 7,
            19..=26 if self.frame.ext => 15,
            27..=31 if self.frame.ext => 14,
            32 if self.frame.ext => 12,
            33 if self.frame.ext => 13,
            14 | 34 if self.pos < self.frame.header() - 4 => 9,
            p if p < self.frame.header() => 11,
            p if p < self.frame.crc_start() => 10,
            _ => 8,
        }
    }
    pub fn alc(&self) -> Option<u8> {
        (self.trailer == 0
            && !self.stuff
            && (1..=if self.frame.ext { 32 } else { 13 }).contains(&self.pos))
        .then(|| self.pos - 1)
    }
    pub fn tx(&self, f: Frame) -> bool {
        if self.trailer != 0 {
            return true;
        }
        if self.stuff {
            return !self.last;
        }
        let p = self.pos;
        let bit = |v: u32, n: u8| v & (1 << n) != 0;
        match p {
            0 => false,
            1..=11 => bit(f.id, if f.ext { 29 - p } else { 11 - p }),
            12 => f.ext || f.rtr,
            13 => f.ext,
            14..=31 if f.ext => bit(f.id, 31 - p),
            32 if f.ext => f.rtr,
            p if p < f.header() - 4 => false,
            p if p < f.header() => bit(u32::from(f.dlc), f.header() - 1 - p),
            p if p < f.crc_start() => {
                let i = p - f.header();
                bit(u32::from(f.data[usize::from(i / 8)]), 7 - i % 8)
            }
            _ => bit(u32::from(self.crc), f.crc_start() + 14 - p),
        }
    }
    pub fn crc_ok(&self) -> bool {
        self.crc == self.received
    }
    // Consume a stuffed-region bit; return ECC type on failure.
    pub fn receive(&mut self, b: bool) -> Result<(), u8> {
        if self.stuff && self.last == b {
            return Err(0x80);
        }
        self.run = if self.last == b { self.run + 1 } else { 1 };
        self.last = b;
        if self.stuff {
            self.stuff = false;
        } else {
            let p = self.pos;
            let f = &mut self.frame;
            let payload = p >= f.header() && p < f.crc_start();
            let crc = p >= f.crc_start();
            match p {
                0 if b => return Err(0x40),
                1..=11 => f.id = f.id << 1 | u32::from(b),
                12 => self.srtr = b,
                13 => {
                    f.ext = b;
                    f.rtr = !b && self.srtr;
                    if b && !self.srtr {
                        return Err(0x40);
                    }
                }
                14..=31 if f.ext => f.id = f.id << 1 | u32::from(b),
                32 if f.ext => f.rtr = b,
                p if p >= f.header() - 4 && p < f.header() => f.dlc = f.dlc << 1 | u8::from(b),
                _ if payload => {
                    let i = usize::from((p - f.header()) / 8);
                    f.data[i] = f.data[i] << 1 | u8::from(b)
                }
                _ if crc => self.received = self.received << 1 | u16::from(b),
                _ if b => return Err(0x40),
                _ => (),
            }
            if !crc {
                self.crc = crc_bit(self.crc, b)
            }
            self.pos += 1;
            self.stuff = self.run == 5;
        }
        if self.pos == self.frame.crc_start() + 15 && !self.stuff {
            self.trailer = 1
        }
        Ok(())
    }
    // A restore must not admit a cursor inconsistent with its locked frame.
    // Reconstruct the stuffed prefix only during validation, never on a bus tick.
    pub fn matches_tx(&self, f: Frame) -> bool {
        if self.pos > f.crc_start() + 15 {
            return false;
        }
        let mut w = Self::default();
        for _ in 0..=147 {
            if w.pos == self.pos && w.stuff == self.stuff {
                w.trailer = self.trailer;
                return w == *self;
            }
            if w.trailer != 0 || w.pos > self.pos {
                return false;
            }
            if w.receive(w.tx(f)).is_err() {
                return false;
            }
        }
        false
    }
    fn reachable(&self) -> bool {
        // Unfilled decoder fields are right-aligned shift registers. Fill
        // their unsampled suffix with zero to replay exactly the saved prefix.
        let mut f = self.frame;
        let width = if f.ext { 29 } else { 11 };
        let ids = self.pos.saturating_sub(1).min(11)
            + if f.ext {
                self.pos.saturating_sub(14).min(18)
            } else {
                0
            };
        f.id <<= width - ids;
        if self.pos == 13 {
            f.rtr = self.srtr
        }
        let h = f.header();
        f.dlc <<= 4 - self.pos.saturating_sub(h - 4).min(4);
        for (i, d) in f.data.iter_mut().enumerate() {
            let n = self.pos.saturating_sub(h + 8 * i as u8).min(8);
            if n == 0 && *d != 0 {
                return false;
            }
            if n != 0 {
                *d <<= 8 - n
            }
        }
        let crc_n = self.pos.saturating_sub(f.crc_start());
        let seq = u32::from(self.received) << (15 - crc_n);
        let mut w = Self::default();
        for _ in 0..=147 {
            if w.pos == self.pos && w.stuff == self.stuff {
                w.trailer = self.trailer;
                return w == *self;
            }
            if w.pos > self.pos || w.trailer != 0 {
                return false;
            }
            let b = if !w.stuff && w.pos >= f.crc_start() {
                seq & (1 << (f.crc_start() + 14 - w.pos)) != 0
            } else {
                w.tx(f)
            };
            if w.receive(b).is_err() {
                return false;
            }
        }
        false
    }
    pub fn valid(&self) -> bool {
        let f = self.frame;
        let ids = self.pos.saturating_sub(1).min(11)
            + if f.ext {
                self.pos.saturating_sub(14).min(18)
            } else {
                0
            };
        let n = self.pos.saturating_sub(f.header() - 4).min(4);
        self.pos <= f.crc_start() + 15
            && self.trailer <= 10
            && self.crc < 0x8000
            && self.received < 0x8000
            && f.id < 1 << ids
            && f.dlc < 1 << n
            && (!f.ext || self.pos >= 14 && self.srtr)
            && (!f.rtr || self.pos >= if f.ext { 33 } else { 14 })
            && self.run <= 5
            && self.stuff == (self.run == 5)
            && (self.run == 0) == (self.pos == 0)
            && (self.trailer != 0) == (self.pos == f.crc_start() + 15 && !self.stuff)
            && self.reachable()
    }
}
