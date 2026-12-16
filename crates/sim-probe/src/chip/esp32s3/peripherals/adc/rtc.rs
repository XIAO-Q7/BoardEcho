use super::*;
const READER: [usize; 2] = [0, 0x24];
const MEAS: [usize; 2] = [0xc, 0x30];
impl Adc {
    fn domain(&self, bit: u32, e: &Entropy, env: Env) -> bool {
        env.awake
            && self.s(0x104, e) & !self.sens[0x108 / 4] & (1 << bit) != 0
            && self.s(0x3c, e) >> 29 & 3 != 2
    }
    pub(super) fn sar_on(&self, e: &Entropy, env: Env) -> bool {
        self.domain(30, e, env)
    }
    fn reader_rate(&self, e: &Entropy, env: Env) -> u64 {
        if !self.sar_on(e, env) {
            0
        } else if env.rtc_clk & (1 << 29) == 0 {
            8
        } else if env.rtc_clk & ((1 << 6) | (1 << 25)) == 0 {
            7
        } else {
            0
        }
    }
    fn temp_rate(&self, e: &Entropy, env: Env) -> u64 {
        if self.domain(29, e, env) && env.rtc_clk & ((1 << 6) | (1 << 25)) == 0 {
            7
        } else {
            0
        }
    }
    pub(super) fn sens_edges(
        &mut self,
        off: usize,
        v: u32,
        old: u32,
        e: &mut Entropy,
        sar: &[u8; 16],
        env: Env,
    ) -> Result<(), Error> {
        if let Some(u) = READER.iter().position(|&n| n == off) {
            if let Some(p) = &mut self.readers[u] {
                if v >> 19 & 255 != 0 {
                    return Err("RTC ADC multisampling unsupported");
                }
                p.left = (p.left * u64::from(1 + (v & 255))).div_ceil(u64::from(1 + (old & 255)));
            }
        }
        if let Some(u) = MEAS.iter().position(|&n| n == off) {
            if v & !old & (1 << 17) == 0 {
                return Ok(());
            }
            if v & 0x80040000 != 0x80040000
                || !self.sar_on(e, env)
                || u == 0 && self.s(0x10, e) >> 31 != 0
            {
                return Err("RTC ADC trigger without power, pad or software ownership");
            }
            if self.readers[u].is_some() {
                return Err("RTC ADC reader busy");
            }
            let reader = self.sens[READER[u] / 4];
            if reader >> 19 & 255 != 0 {
                return Err("RTC ADC multisampling unsupported");
            }
            let mask = v >> 19 & 0xfff;
            let mut value = if mask == 0 && sar[7] & (1 << (5 + 2 * u)) != 0 {
                let code = u16::from(sar[3 * u]) | u16::from(sar[3 * u + 1] & 15) << 8;
                2048u16.saturating_sub(code)
            } else if mask.count_ones() == 1 && mask < 1024 {
                let c = mask.trailing_zeros() as usize;
                self.raw(u, c, self.sens[[0x14, 0x38][u] / 4] >> (2 * c) & 3)
            } else {
                return Err("RTC ADC needs one pad or internal calibration ground");
            };
            if reader & (1 << (28 + u)) != 0 {
                value ^= 4095
            }
            if u == 1 && !self.grant(true, e) {
                value = 1 << 14
            }
            self.readers[u] = Some(Conversion {
                left: u64::from((reader & 255) + 1) * 25 * 192,
                value,
            });
            self.sens[off / 4] &= !(1 << 16);
        }
        if off == 0x50 {
            if v & 0xc00000 != 0xc00000 || v & (1 << 24) == 0 {
                self.temp = None;
                self.sens[off / 4] &= !(1 << 8);
            } else if old & (1 << 24) == 0 {
                if !self.domain(29, e, env)
                    || self.sens[0x54 / 4] >> 12 & 3 != 1
                    || v & (1 << 13) != 0
                {
                    return Err("TSENS trigger without enabled power and clock");
                }
                let offset = match sar[6] & 15 {
                    5 => -2,
                    7 => -1,
                    15 => 0,
                    11 => 1,
                    10 => 2,
                    _ => return Err("unknown TSENS DAC range"),
                };
                let raw = (10 * self.mc + 278800 * offset + 205200 + 2193)
                    .div_euclid(4386)
                    .clamp(0, 255);
                self.temp = Some(Conversion {
                    left: 32 * 192,
                    value: raw as u16,
                });
                self.sens[off / 4] &= !(1 << 8);
            }
        }
        if off == 0x3c && v >> 29 & 3 == 2 || off == 0x54 && v >> 12 & 3 != 1 {
            self.temp = None;
            self.sens[0x50 / 4] &= !0x100;
        }
        if off == 0x108 {
            if v & !old & (1 << 30) != 0 {
                self.readers = [None; 2];
                for off in (0..=0x40).step_by(4) {
                    if let Some((reset, _, _)) = sens_field(off) {
                        self.sens[off / 4] = reset;
                    }
                    let a = SENS + off as u64;
                    if Entropy::legacy_mask(a) != 0 {
                        e.write(a, 0);
                    }
                }
                self.stop_scan();
            }
            if v & !old & (1 << 29) != 0 {
                self.temp = None;
                self.sens[0x50 / 4] = 0x19000;
                self.sens[0x54 / 4] = 0x4002;
            }
        }
        Ok(())
    }
    pub(super) fn rtc_distance(&self, e: &Entropy, env: Env) -> Option<u64> {
        let r = self.reader_rate(e, env);
        let t = self.temp_rate(e, env);
        self.readers
            .iter()
            .flatten()
            .filter(|_| r != 0)
            .map(|p| p.left.div_ceil(r))
            .chain(self.temp.filter(|_| t != 0).map(|p| p.left.div_ceil(t)))
            .min()
    }
    pub(super) fn rtc_elapse(&mut self, q: u64, e: &Entropy, env: Env) -> u32 {
        let mut irq = 0;
        let rate = self.reader_rate(e, env);
        for u in 0..2 {
            if let Some(p) = &mut self.readers[u] {
                p.left = p.left.saturating_sub(q * rate);
                if p.left == 0 {
                    let data = u32::from(p.value);
                    self.sens[MEAS[u] / 4] = (self.sens[MEAS[u] / 4] & !0x1ffff) | 0x10000 | data;
                    self.readers[u] = None;
                    if self.sens[READER[u] / 4] & (1 << (29 + u)) != 0 {
                        irq |= 1 << [11, 14][u]
                    }
                }
            }
        }
        let rate = self.temp_rate(e, env);
        if let Some(p) = &mut self.temp {
            p.left = p.left.saturating_sub(q * rate);
            if p.left == 0 {
                self.sens[0x50 / 4] = (self.sens[0x50 / 4] & !0x1ff) | 0x100 | u32::from(p.value);
                self.temp = None;
                if self.sens[0x50 / 4] & (1 << 12) != 0 {
                    irq |= 1 << 12
                }
            }
        }
        irq
    }
    // Only the two simulated clients request the shared ADC2 reader. The force
    // priority bits do not create a request in the absence of RF traffic.
    pub(super) fn grant(&mut self, rtc: bool, e: &Entropy) -> bool {
        let arb = self.a(0x38, e);
        let busy = if rtc {
            self.scan.samples[1].is_some()
        } else {
            self.readers[1].is_some_and(|p| p.value < 4096)
        };
        let won = if self.s(0x34, e) >> 31 != 0 {
            rtc
        } else if arb & 32 != 0 {
            arb & 28 == if rtc { 8 } else { 4 }
        } else if !busy {
            true
        } else if arb & (1 << 12) == 0 || arb >> 6 & 3 == arb >> 8 & 3 {
            rtc == self.scan.rtc_turn
        } else {
            (arb >> 8 & 3 > arb >> 6 & 3) == rtc
        };
        if won {
            self.scan.rtc_turn = !rtc;
            if busy {
                if rtc {
                    self.scan.samples[1] = None;
                    self.scan.denied = self.scan.denied.saturating_add(1);
                } else if let Some(p) = &mut self.readers[1] {
                    p.value = 2 << 14;
                }
            }
        }
        won
    }
}
impl Adc {
    pub(in crate::chip::esp32s3) fn ulp_sample(
        &self,
        w: u32,
        e: &Entropy,
        sar: &[u8; 16],
        env: Env,
    ) -> Result<(u64, u16), Error> {
        if w >> 28 == 5 {
            let u = (w >> 6 & 1) as usize;
            let mux = (w >> 2 & 15) as usize;
            if !(1..=10).contains(&mux)
                || !self.sar_on(e, env)
                || self.readers[u].is_some()
                || self.scan.conversion != 0
                || self.s(MEAS[u], e) >> 31 != 0
                || self.s(READER[u], e) >> 19 & 255 != 0
            {
                return Err("unsupported or busy ULP ADC reader");
            }
            let c = mux - 1;
            let amp = self.s(0x18, e);
            let cycles = 23
                + (amp & 65535).max(1)
                + (amp >> 16).max(1)
                + (self.s(0x1c, e) >> 16).max(1)
                + 12 // S3 SAR resolution
                + u32::from(sar[2] & 7);
            let mut value = self.raw(u, c, self.s([0x14, 0x38][u], e) >> (2 * c) & 3);
            if self.s(READER[u], e) & (1 << (28 + u)) != 0 {
                value ^= 4095;
            }
            Ok((u64::from(cycles), value))
        } else {
            // This conversion profile clocks both the FSM and TSENS from undivided RC_FAST.
            if env.rtc_clk & ((1 << 29) | (7 << 12) | (1 << 25) | (1 << 6)) != 1 << 29
                || !self.domain(29, e, env)
                || self.temp.is_some()
                || self.s(0x54, e) >> 12 & 3 != 1
            {
                return Err("unsupported or busy ULP TSENS");
            }
            let offset = match sar[6] & 15 {
                5 => -2,
                7 => -1,
                15 => 0,
                11 => 1,
                10 => 2,
                _ => return Err("unknown TSENS DAC range"),
            };
            let raw = (10 * self.mc + 278800 * offset + 205200 + 2193)
                .div_euclid(4386)
                .clamp(0, 255) as u16;
            Ok((
                u64::from(2 + (w >> 2 & 0x3fff) + 3 * ((self.s(0x50, e) >> 14) & 255).max(1)),
                raw,
            ))
        }
    }
}
