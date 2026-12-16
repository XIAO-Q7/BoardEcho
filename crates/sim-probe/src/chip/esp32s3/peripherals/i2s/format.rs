#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub(super) struct Format {
    pub conf: u32,
    pub conf1: u32,
    pub tdm: u32,
    pub timing: u32,
    pub single: u32,
    pub threshold: u16,
}
fn low(n: u32) -> u32 {
    u32::MAX >> (32 - n)
}
impl Format {
    pub fn validate(self, tx: bool, pdm: bool) -> Result<(), &'static str> {
        if self.conf & (1 << 20) != 0 || pdm {
            return Err("active I2S PDM conversion unsupported");
        }
        if self.conf & (1 << 19) == 0 {
            return Err("I2S requires TDM framing");
        }
        if self.conf & (1 << 12) == 0 {
            return Err("active I2S G.711 conversion unsupported");
        }
        if self.timing != 0 || tx && self.conf1 & (1 << 30) == 0 {
            return Err("active I2S timing taps unsupported");
        }
        if !matches!(self.width(), 8 | 16 | 24 | 32)
            || !matches!(self.valid_bits(), 8 | 16 | 24 | 32)
            || self.frame() != 2 * (1 + (self.conf1 >> 18 & 63))
            || self.pulse() > self.frame()
            || self.mask() == 0
        {
            return Err("invalid I2S frame geometry");
        }
        if !tx && (self.threshold == 0 || self.stop_mode() == 3) {
            return Err("invalid I2S receiver stop mode or byte EOF threshold");
        }
        if !self.slave() && self.k() == 2 {
            return Err("forbidden I2S BCK divisor two");
        }
        Ok(())
    }
    pub fn pulse(self) -> u32 {
        1 + (self.conf1 & 127)
    }
    pub fn polarity(self) -> bool {
        self.conf & (1 << 17) != 0
    }
    pub fn width(self) -> u32 {
        1 + (self.conf1 >> 24 & 31)
    }
    pub fn valid_bits(self) -> u32 {
        1 + (self.conf1 >> 13 & 31)
    }
    pub fn slots(self) -> u32 {
        1 + (self.tdm >> 16 & 15)
    }
    pub fn frame(self) -> u32 {
        self.width() * self.slots()
    }
    pub fn shift(self) -> u32 {
        self.conf1 >> 29 & 1
    }
    pub fn k(self) -> u64 {
        1 + u64::from(self.conf1 >> 7 & 63)
    }
    pub fn slave(self) -> bool {
        self.conf & 8 != 0
    }
    pub fn stop_mode(self) -> u32 {
        self.conf >> 13 & 3
    }
    pub fn mask(self) -> u32 {
        self.tdm & low(self.slots())
    }
    pub fn rx_mask(self) -> u32 {
        let mask = self.mask();
        if self.conf & 32 == 0 || mask.count_ones() == 1 {
            mask
        } else {
            let rest = if self.conf & 512 != 0 {
                mask
            } else {
                mask & (mask - 1)
            };
            rest.isolate_lowest_one()
        }
    }
    pub fn bytes(self) -> usize {
        if self.valid_bits() == 24 && self.conf & (1 << 16) != 0 {
            4
        } else {
            self.valid_bits().div_ceil(8) as usize
        }
    }
    pub fn tx_bytes(self) -> usize {
        self.bytes()
            * if self.tdm & (1 << 20) != 0 {
                self.slots()
            } else {
                self.mask().count_ones()
            } as usize
    }
    pub fn to_wire(self, datum: u32) -> u32 {
        let w = self.width();
        let v = self.valid_bits();
        let x = datum & low(v);
        let x = if self.conf & (1 << 15) != 0 {
            x << w.saturating_sub(v)
        } else {
            x
        };
        if self.conf & (1 << 18) != 0 {
            x.reverse_bits() >> (32 - w)
        } else {
            x & low(w)
        }
    }
    pub fn unpack_slot(self, mut x: u32) -> u32 {
        let w = self.width();
        let v = self.valid_bits();
        if self.conf & (1 << 18) != 0 {
            x = x.reverse_bits() >> (32 - w);
        }
        if self.conf & (1 << 15) != 0 {
            x >>= w.saturating_sub(v);
        }
        x & low(v)
    }
    pub fn lane(self, i: usize) -> u32 {
        8 * (if self.conf & 128 != 0 {
            self.bytes() - 1 - i
        } else {
            i
        }) as u32
    }
}
