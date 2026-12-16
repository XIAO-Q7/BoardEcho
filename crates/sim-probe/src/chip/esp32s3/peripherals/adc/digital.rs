use super::*;
impl Adc {
    fn boot_patterns(&self, e: &Entropy) -> bool {
        self.a(0, e) & 0x7f8039 == 8
            && self.a(0x18, e) == 0xafffff
            && self.a(0x28, e) == 0xafffff
            && self.apb[0x6c / 4] >> 31 == 0
    }
    pub(super) fn auto(&self, e: &Entropy) -> bool {
        self.a(4, e) & 0x1000800 == 0x1000800 && self.a(0, e) & 1 == 0 && !self.boot_patterns(e)
    }
    pub(super) fn clocks(&self, e: &Entropy, env: Env) -> Option<(u64, u64)> {
        let ctrl = self.a(0, e);
        let clock = self.a(0x70, e);
        if !env.apb_on
            || !self.sar_on(e, env)
            || ctrl & 64 == 0
            || ctrl >> 27 & 3 == 2
            || self.apb[0x6c / 4] & (1 << 30) != 0
        {
            return None;
        }
        let source = match clock >> 21 & 3 {
            1 => env.pll,
            2 => env.apb,
            _ => return None,
        };
        let b = u64::from(clock >> 8 & 63).max(1);
        let a = u64::from(clock >> 14 & 63);
        Some((source * (b * (1 + u64::from(clock & 255)) + a), b))
    }
    fn target(&self, e: &Entropy) -> u64 {
        u64::from(self.a(4, e) >> 12 & 4095) * 2
    }
    fn latency(&self, e: &Entropy) -> u64 {
        25 * u64::from(1 + (self.a(0, e) >> 7 & 255))
    }
    pub(super) fn stop_scan(&mut self) {
        self.scan.trigger = 0;
        self.scan.conversion = 0;
        self.scan.samples = [None; 2];
        self.scan.count = 0;
        self.scan.alt = false;
    }
    pub(super) fn check_digital_write(
        &self,
        off: usize,
        v: u32,
        old: u32,
        e: &Entropy,
        env: Env,
    ) -> Result<(), Error> {
        if off == 8
            && [v >> 29 & 7, v >> 26 & 7]
                .into_iter()
                .any(|c| matches!(c, 5 | 7))
            && (self.auto(e) || self.scan.conversion != 0)
        {
            return Err("invalid active ADC filter factor");
        }
        if off == 0x6c && old >> 31 != 0 && v >> 31 != 0 && (old ^ v) & 65535 != 0 {
            return Err("stop ADC export before changing frame length");
        }
        if off == 0 && v & (1 << 26) != 0 {
            return Err("ADC to I2S transport unsupported");
        }
        if off == 0x6c && v >> 31 != 0 && v & 65535 == 0 {
            return Err("ADC frame requires nonzero EOF_NUM");
        }
        let start = off == 4 && v & !old & (1 << 24) != 0 || off == 0 && v & 3 == 3 && old & 2 == 0;
        if off == 0
            && start
            && (!self.sar_on(e, env)
                || v & 64 == 0
                || v >> 27 & 3 == 2
                || self.scan.conversion != 0
                || self.apb[0x6c / 4] & (1 << 30) != 0)
        {
            return Err("manual digital ADC trigger while gated, reset or busy");
        }
        let ctrl = if off == 0 { v } else { self.a(0, e) };
        let ctrl2 = if off == 4 { v } else { self.a(4, e) };
        let auto = ctrl2 & 0x1000800 == 0x1000800 && ctrl & 1 == 0;
        if !start && (!auto || !matches!(off, 0 | 4 | 0x18..=0x34 | 0x70)) {
            return Ok(());
        }
        if self.boot_patterns(e) && !self.auto(e) {
            return Ok(());
        }
        let clk = if off == 0x70 { v } else { self.a(0x70, e) };
        let a = clk >> 14 & 63;
        let b = clk >> 8 & 63;
        if a != 0 && a >= b {
            return Err("unsupported ADC fractional divider");
        }
        let sel = clk >> 21 & 3;
        let pause_source = !start && off == 0x70 && sel == 0;
        if ctrl >> 3 & 3 == 3 || !(pause_source || (1..=2).contains(&sel)) || !env.apb_on {
            return Err("unsupported ADC mode or clock");
        }
        if (off == 4 || auto)
            && (ctrl2 & (1 << 11) == 0 || (ctrl2 >> 12 & 4095) * 2 < 25 * (1 + (ctrl >> 7 & 255)))
        {
            return Err("unsupported ADC trigger source or cadence");
        }
        for u in 0..2 {
            if ctrl >> 3 & 3 == 0 && ctrl >> 5 & 1 != u as u32 {
                continue;
            }
            if u == 0 && self.s(0x10, e) >> 31 == 0 {
                return Err("ADC1 digital reader not selected");
            }
            for i in 0..=ctrl >> (15 + 4 * u) & 15 {
                let tab = 0x18 + 16 * u + 4 * (i as usize / 4);
                let word = if off == tab { v } else { self.a(tab, e) };
                if (word >> (18 - 6 * (i % 4))) & 63 >= 40 {
                    return Err("invalid ADC pattern channel");
                }
            }
        }
        for f in 0..2 {
            if matches!(self.factor_code(f), 5 | 7) {
                return Err("invalid ADC filter factor");
            }
        }
        Ok(())
    }
    fn pattern(&self, u: usize, i: u8, e: &Entropy) -> u32 {
        self.a(0x18 + 16 * u + 4 * usize::from(i / 4), e) >> (18 - 6 * (i % 4)) & 63
    }
    fn factor_code(&self, f: usize) -> u32 {
        self.apb[2] >> (29 - 3 * f) & 7
    }
    pub(super) fn digital_edges(&mut self, off: usize, old: u32, v: u32, e: &Entropy, env: Env) {
        let rise = v & !old;
        match off {
            0 => {
                for u in 0..2 {
                    let len = (v >> (15 + 4 * u) & 15) as u8 + 1;
                    if rise & (1 << (23 + u)) != 0 || self.scan.pointers[u] >= len {
                        self.scan.pointers[u] = 0
                    }
                }
                if !self.auto(e) && self.scan.trigger != 0 {
                    self.stop_scan();
                }
                if rise & 2 != 0 && v & 1 != 0 {
                    self.trigger(e);
                    self.scan.conversion =
                        self.clocks(e, env).map_or(0, |(p, _)| self.latency(e) * p);
                }
            }
            4 if !self.auto(e) && self.scan.trigger != 0 => self.stop_scan(),
            4 if (old ^ v) & (1 << 24) != 0 => {
                self.stop_scan();
            }
            0x6c => {
                if rise & (1 << 30) != 0 {
                    self.stop_scan();
                    self.scan.pointers = [0; 2];
                }
                if rise & (1 << 30) != 0 || (old ^ v) & (1 << 31) != 0 {
                    self.scan.words.clear();
                    self.scan.frame = 0;
                    self.scan.broken = false;
                }
            }
            8 | 0x3c => {
                for f in 0..2 {
                    let mask = if off == 8 {
                        7 << (29 - 3 * f)
                    } else {
                        31 << (19 - 5 * f)
                    };
                    if (old ^ v) & mask != 0 || off == 0x3c && rise >> 31 != 0 {
                        self.scan.history[f] = None;
                    }
                }
            }
            _ => (),
        }
    }
    pub(in crate::chip::esp32s3) fn configure(&mut self, e: &Entropy, env: Env) {
        let Some((p, _)) = self.clocks(e, env) else {
            return;
        };
        if self.scan.period != 0 && p != self.scan.period {
            for n in [&mut self.scan.conversion, &mut self.scan.trigger] {
                *n = (u128::from(*n) * u128::from(p)).div_ceil(u128::from(self.scan.period)) as u64;
            }
        }
        self.scan.period = p;
        if self.scan.trigger == 0 && self.auto(e) && self.allowed(e) {
            self.scan.trigger = self.target(e) * p
        }
    }
    fn allowed(&self, e: &Entropy) -> bool {
        let v = self.a(4, e);
        v & 1 == 0 || self.scan.count < (v >> 1 & 255)
    }
    fn trigger(&mut self, e: &Entropy) {
        let ctrl = self.a(0, e);
        #[cfg(test)]
        crate::chip::esp32s3::p8_idle_controls::work(41);
        let mode = ctrl >> 3 & 3;
        for u in 0..2 {
            if mode == 0 && ctrl >> 5 & 1 != u as u32
                || mode == 2 && usize::from(self.scan.alt) != u
            {
                continue;
            }
            let entry = self.pattern(u, self.scan.pointers[u], e);
            let channel = (entry >> 2) as u8;
            if channel >= 10 || u == 1 && !self.grant(false, e) {
                self.scan.denied = self.scan.denied.saturating_add(1);
                continue;
            }
            let mut value = self.raw(u, usize::from(channel), entry & 3);
            if self.a(4, e) & (1 << (9 + u)) != 0 {
                value ^= 4095
            }
            self.scan.samples[u] = Some(Sample { channel, value });
        }
        if mode == 2 {
            self.scan.alt = !self.scan.alt
        }
    }
    fn complete(&mut self, u: usize, s: Sample, e: &Entropy) {
        let len = (self.a(0, e) >> (15 + 4 * u) & 15) as u8 + 1;
        self.scan.pointers[u] = (self.scan.pointers[u] + 1) % len;
        let x = u32::from(s.value);
        let c = u32::from(s.channel);
        self.apb[[0x40, 0x78][u] / 4] = x;
        self.apb[0x60 / 4] |= 1 << (31 - u);
        let sel = (u as u32) << 3 | (c & 7);
        for f in 0..2 {
            let t = self.apb[0x44 / 4 + f];
            let en = self.apb[0x58 / 4];
            if en & (1 << (31 - f)) != 0 && (t & 31 == sel || en & (1 << 27) != 0) {
                if x > (t >> 5 & 8191) {
                    self.apb[0x60 / 4] |= 1 << (29 - f)
                }
                if x < (t >> 18 & 8191) {
                    self.apb[0x60 / 4] |= 1 << (27 - f)
                }
            }
        }
        let mut y = x;
        for f in 0..2 {
            let code = self.factor_code(f);
            if code == 0 || self.a(0x3c, e) >> (19 - 5 * f) & 31 != sel + 8 {
                continue;
            }
            let k = 1 << code;
            if let Some(prev) = self.scan.history[f] {
                y = ((k - 1) * u32::from(prev) + x + k / 2) / k;
            }
            self.scan.history[f] = Some(y as u16);
            break;
        }
        if self.apb[0x6c / 4] >> 31 == 0 || self.scan.broken {
            return;
        }
        if self.scan.words.len() == 2 {
            self.scan.lost = self.scan.lost.saturating_add(1);
            return;
        }
        self.scan.frame += 1;
        let eof = self.scan.frame >= self.apb[0x6c / 4] as u16;
        if eof {
            self.scan.frame = 0
        }
        let tag = if self.a(0, e) & (1 << 25) != 0 {
            u as u32
        } else {
            0
        };
        self.scan.words.push_back(Word {
            bits: y | (c << 13) | (tag << 17),
            byte: 0,
            eof,
        });
    }
    pub(in crate::chip::esp32s3) fn distance(&self, e: &Entropy, env: Env) -> Option<u64> {
        self.rtc_distance(e, env)
            .into_iter()
            .chain(self.clocks(e, env).and_then(|(_, b)| {
                [self.scan.trigger, self.scan.conversion]
                    .into_iter()
                    .filter(|&x| x != 0)
                    .min()
                    .map(|x| x.div_ceil(b))
            }))
            .min()
    }
    pub(in crate::chip::esp32s3) fn elapse(&mut self, q: u64, e: &Entropy, env: Env) -> u32 {
        #[cfg(test)]
        crate::chip::esp32s3::p8_idle_controls::work(40);
        let irq = self.rtc_elapse(q, e, env);
        let Some((p, b)) = self.clocks(e, env) else {
            return irq;
        };
        let elapsed = q * b;
        if self.scan.conversion != 0 {
            self.scan.conversion = self.scan.conversion.saturating_sub(elapsed);
            if self.scan.conversion == 0 {
                for u in 0..2 {
                    if let Some(s) = self.scan.samples[u].take() {
                        self.complete(u, s, e)
                    }
                }
                self.scan.count = self.scan.count.saturating_add(1);
                if !self.allowed(e) {
                    self.scan.trigger = 0;
                }
            }
        }
        if self.scan.trigger != 0 {
            if self.scan.trigger <= elapsed {
                let carry = elapsed - self.scan.trigger;
                self.trigger(e);
                self.scan.trigger = (self.target(e) * p).saturating_sub(carry);
                self.scan.conversion = (self.latency(e) * p).saturating_sub(carry);
            } else {
                self.scan.trigger -= elapsed
            }
        }
        irq
    }
    pub(in crate::chip::esp32s3) fn service(&mut self, g: &mut gdma::Gdma) {
        while let Some(w) = self.scan.words.front_mut() {
            #[cfg(test)]
            crate::chip::esp32s3::p8_idle_controls::work(43);
            match g.available(8, false) {
                gdma::Availability::Waiting => break,
                gdma::Availability::Exhausted => {
                    self.scan.lost = self.scan.lost.saturating_add(self.scan.words.len() as u32);
                    self.scan.words.clear();
                    self.scan.broken = true;
                    self.scan.frame = 0;
                    break;
                }
                gdma::Availability::Ready => {
                    g.receive(
                        8,
                        w.bits.to_le_bytes()[usize::from(w.byte)],
                        w.byte == 3 && w.eof,
                    );
                    w.byte += 1;
                    if w.byte == 4 {
                        self.scan.words.pop_front();
                    }
                }
            }
        }
    }
}
