//! H5 clock control. Deadlines are in HCLK positions; starting a PLL is
//! conditional on a stable input, not on the order of firmware accesses.
use super::*;
use crate::ip::access;

const CR: u32 = 0;
const CFGR1: u32 = 0x1c;
const BDCR: u32 = 0xf0;
const RSR: u32 = 0xf4;
pub(super) const RESET: &[(u32, u32)] = &[
    // Rev X application entry after SYSRESETREQ and NRST: HSI64 / 2.
    (CR, 0x2b),
    (0x10, 0x00400000),
    (0x18, 0x00200000),
    (0x34, 0x01010280),
    (0x3c, 0x01010280),
    (0x44, 0x01010280),
    (0x88, 0xd0000100),
    (0x8c, 0xc0000000),
    (RSR, 0x0c000000),
];
fn writable(o: u32) -> Option<u32> {
    Some(match o {
        CR => 0x1515151d,
        0x10 => 0x007f0000,
        0x18 => 0x003f0000,
        CFGR1 => 0xfffcbfc7,
        0x20 => 0x007b777f,
        0x28 | 0x2c | 0x30 => 0x00073f3f,
        0x34 | 0x3c | 0x44 => 0x7f7fffff,
        0x38 | 0x40 | 0x48 => 0xfff8,
        0x50 | 0x58 => 0x1ff,
        0x54 => 0,
        0x60 => 0x010ad003 | (1 << 19),
        0x64 => 0x61dff,
        0x6c | 0x94 => 0x111800,
        0x74 => 0xdffec1ff,
        0x78 | 0xa0 => 0x0080022b,
        0x7c | 0xa4 => 0x017f7800,
        0x80 => 0x0010f9e2,
        0x88 => 0xd13ad103,
        0x8c => 0xc0061dff,
        0x9c => 0xdffec9ff,
        0xa8 => 0x0030f9e2,
        0xd8 => 0xbfffffff,
        0xdc => 0x77777777,
        0xe0 => 0x0703ffff,
        0xe4 => 0x03ff00ff,
        0xe8 => 0xc03f03ff,
        BDCR => 0x040183bd,
        RSR => 1 << 23,
        _ => return None,
    })
}
impl Rcc {
    pub(crate) fn leave_stop(&mut self, now: u64) {
        if self.params.layout != Layout::H5 {
            return;
        }
        let old = self.hclk_hz();
        let cfg = self.reg(CFGR1);
        let csi = cfg & 64 != 0;
        self.regs
            .insert(CR, (self.reg(CR) & 0xc003c) | if csi { 0x300 } else { 3 });
        self.regs.insert(CFGR1, (cfg & !0x3f) | u32::from(csi));
        self.reconcile(now, old);
    }
    fn oscillator(&self, index: u32) -> u64 {
        let cr = self.reg(CR);
        match index {
            1 if cr & 2 != 0 => 64_000_000 >> ((cr >> 3) & 3),
            2 if cr & (1 << 9) != 0 => 4_000_000,
            3 if cr & (1 << 17) != 0 => self.params.hse_hz,
            _ => 0,
        }
    }
    fn vco(&self, i: u32) -> u64 {
        let cfg = self.reg(0x28 + i * 4);
        let m = u64::from((cfg >> 8) & 63);
        if m == 0 {
            return 0;
        }
        let input = self.oscillator(cfg & 3);
        let div = self.reg(0x34 + 8 * i);
        let n = u64::from((div & 511) + 1);
        let frac = if cfg & 16 != 0 {
            u64::from(self.reg(0x38 + 8 * i) >> 3)
        } else {
            0
        };
        let wide = cfg & 32 == 0;
        let (min_input, min_vco, max_vco) = if wide {
            (2_000_000, 128_000_000, 560_000_000)
        } else {
            (1_000_000, 150_000_000, 420_000_000)
        };
        if n < 4 || input < min_input * m || input > 16_000_000 * m || (!wide && frac != 0) {
            return 0;
        }
        let vco = input * (8192 * n + frac) / (8192 * m);
        if (min_vco..=max_vco).contains(&vco) {
            vco
        } else {
            0
        }
    }
    fn output(&self, i: u32, out: u32) -> u64 {
        if self.reg(CR) & (1 << (25 + i * 2)) == 0
            || self.reg(0x28 + i * 4) & (1 << (16 + out)) == 0
        {
            return 0;
        }
        let shift = [9, 16, 24][out as usize];
        self.vco(i) / u64::from(((self.reg(0x34 + i * 8) >> shift) & 127) + 1)
    }
    fn mux(&self, sw: u32) -> u64 {
        match sw {
            0..=2 => self.oscillator(sw + 1),
            3 => self.output(0, 0),
            _ => 0,
        }
    }
    pub(super) fn h5_sysclk(&self) -> u64 {
        self.mux((self.reg(CFGR1) >> 3) & 7)
    }
    pub(super) fn h5_source(&self, s: ClockSource) -> f64 {
        match s {
            ClockSource::Bus(b) => self.hclk_hz() as f64 / self.pclk_div(b.into()) as f64,
            ClockSource::Mco => {
                // TIM15 TI1 takes MCO2 after its prescaler, not the GPIO pad.
                let div = (self.reg(CFGR1) >> 25) & 15;
                let source = match self.reg(CFGR1) >> 29 {
                    0 => ClockSource::Sysclk,
                    1 => ClockSource::Pll(2, 0),
                    2 => ClockSource::Hse,
                    3 => ClockSource::Pll(1, 0),
                    4 => ClockSource::Csi,
                    5 => ClockSource::Lsi,
                    _ => return 0.,
                };
                if div == 0 {
                    0.
                } else {
                    self.h5_source(source) / f64::from(div)
                }
            }
            ClockSource::Hclk => self.hclk_hz() as f64,
            ClockSource::Sysclk => self.h5_sysclk() as f64,
            ClockSource::Hsi => self.oscillator(1) as f64,
            ClockSource::Csi => self.oscillator(2) as f64,
            ClockSource::Peripheral => self.oscillator((self.reg(0xe8) >> 30) + 1) as f64,
            ClockSource::ExternalAudio => 0., // no external I2S source attached
            ClockSource::Hse => self.oscillator(3) as f64,
            ClockSource::Hsi48 if self.reg(CR) & (1 << 13) != 0 => 48_000_000.,
            ClockSource::Lsi if self.reg(BDCR) & (1 << 27) != 0 => self.params.lsi_hz,
            ClockSource::Lse if self.reg(BDCR) & 2 != 0 => self.params.lse_hz,
            ClockSource::Pll(n @ 1..=3, o @ 0..=2) => self.output((n - 1).into(), o.into()) as f64,
            _ => 0.,
        }
    }
    fn schedule(&mut self, o: u32, bit: u32, on: bool, us: u64, now: u64) {
        let mask = 1 << bit;
        if !on {
            self.pending.remove(&(o, mask));
            self.regs.insert(o, self.reg(o) & !mask);
        } else if self.reg(o) & mask == 0 {
            let ticks = (self.hclk_hz() * us).div_ceil(1_000_000).max(1);
            if let Some(t) = now.checked_add(ticks) {
                self.pending.entry((o, mask)).or_insert(t);
            }
        }
    }
    pub(crate) fn request_watchdog_lsi(&mut self, now: u64) {
        if self.params.layout == Layout::H5 && !self.watchdog_lsi {
            self.watchdog_lsi = true;
            self.reconcile(now, self.hclk_hz());
        }
    }
    fn reconcile(&mut self, now: u64, old_hz: u64) {
        // Publish a requested source only after RDY (and the PLL P gate).
        let cfgr = self.reg(CFGR1);
        let request = cfgr & 7;
        if self.mux(request) > 0 {
            self.regs.insert(CFGR1, (cfgr & !0x38) | (request << 3));
        }
        let new_hz = self.hclk_hz();
        if old_hz != new_hz && old_hz != 0 {
            for due in self.pending.values_mut() {
                let ticks = (u128::from(due.saturating_sub(now)) * u128::from(new_hz))
                    .div_ceil(old_hz.into());
                *due = now.saturating_add(u64::try_from(ticks).unwrap_or(u64::MAX));
            }
        }
        let cr = self.reg(CR);
        // Fixed estimates for uncalibrated sources. Only PLL and LSI use DS14258 typicals.
        for (bit, us) in [(0, 2), (8, 2), (12, 4), (16, self.params.hse_startup)] {
            self.schedule(CR, bit + 1, cr & (1 << bit) != 0, us, now);
        }
        let bd = self.reg(BDCR);
        self.schedule(
            BDCR,
            1,
            bd & 1 != 0 && self.params.lse_hz > 0.,
            500_000,
            now,
        );
        self.schedule(
            BDCR,
            27,
            (self.watchdog_lsi || bd & (1 << 26) != 0) && self.params.lsi_hz > 0.,
            self.params.lsi_startup,
            now,
        );
        for i in 0..3 {
            let on = cr & (1 << (24 + 2 * i)) != 0 && self.vco(i) > 0;
            let lock = if self.reg(0x28 + 4 * i) & 16 != 0 {
                60
            } else {
                self.params.pll_lock
            };
            self.schedule(CR, 25 + 2 * i, on, lock, now);
        }
    }
    pub(super) fn h5_due(&mut self, t: u64) {
        let old = self.hclk_hz();
        let enabled = self.reg(0x50);
        let regs = &mut self.regs;
        self.pending.retain(|&(o, mask), due| {
            if *due > t {
                return true;
            }
            *regs.entry(o).or_default() |= mask;
            // RDY flags latch only if their interrupt was enabled at the transition.
            let flag = match (o, mask.trailing_zeros()) {
                (BDCR, 27) => 1,
                (BDCR, 1) => 2,
                (CR, 9) => 4,
                (CR, 1) => 8,
                (CR, 17) => 16,
                (CR, 13) => 32,
                (CR, 25) => 64,
                (CR, 27) => 128,
                (CR, 29) => 256,
                _ => 0,
            };
            *regs.entry(0x54).or_default() |= flag & enabled;
            false
        });
        self.reconcile(t, old);
    }
    pub(crate) fn ready_irq(&self) -> bool {
        self.params.layout == Layout::H5 && self.reg(0x54) & self.reg(0x50) & 0x1ff != 0
    }
    pub(super) fn h5_limitation(
        &self,
        o: u32,
        value: Option<u32>,
        a: Access,
    ) -> Option<AccessLimitation> {
        let word = o & !3;
        let Some(mask) = writable(word) else {
            return Some(AccessLimitation::RegisterNotModeled);
        };
        if let Some(payload) = value {
            if word == BDCR {
                let changed = (access::payload(payload, o, a.width) ^ self.reg(BDCR))
                    & mask
                    & access::payload(!0, o, a.width);
                if (!self.backup_unlocked && changed & 0x183bd != 0)
                    || (self.reg(BDCR) & 0x300 != 0
                        && changed & 0x300 != 0
                        && changed & 0x10000 == 0)
                {
                    return Some(AccessLimitation::WriteProtected);
                }
            }
            if (0x28..=0x48).contains(&word) {
                let index = if word < 0x34 {
                    (word - 0x28) / 4
                } else {
                    (word - 0x34) / 8
                };
                let changed = (access::payload(payload, o, a.width) ^ self.reg(word))
                    & mask
                    & access::payload(u32::MAX, o, a.width);
                if self.reg(CR) & (1 << (24 + 2 * index)) != 0 && changed != 0 {
                    return Some(AccessLimitation::WriteProtected);
                }
            }
        }
        let implemented = match word {
            CR => 0x15151119,
            CFGR1 => 0xfe00bf47,
            0x20 => 0x777f,
            0x64 | 0x8c => 0x40cff,
            0x60 | 0x88 => 0x403ad003,
            0x6c | 0x94 => 1 << 20,
            0x28..=0x58 | RSR => mask,
            0x74 | 0x9c => {
                (1 << 24)
                    | (1 << 11)
                    | (15 << 17)
                    | 0x1ff
                    | (3 << 14)
                    | (3 << 21)
                    | (7 << 25)
                    | (3 << 30)
            }
            0x78 | 0xa0 => 0x22b,
            0x7c | 0xa4 => (15 << 11) | (31 << 16) | (1 << 24),
            0x80 | 0xa8 => (15 << 5) | 0x30f802,
            0xe0 => 0x3ffff | (7 << 24),
            0xe4 => 0xff0033,
            0xe8 => (3 << 30) | 0x337,
            0xd8 => 0x3fffffff,
            0xdc => 0x77777777,
            BDCR => 0x04018301,
            _ => 0,
        };
        let bits = access::payload(value?, o, a.width) & mask & !implemented;
        (bits != 0).then_some(AccessLimitation::BitsNotModeled { bits })
    }
    pub(super) fn h5_write(
        &mut self,
        offset: u32,
        value: u32,
        a: Access,
    ) -> Result<Effects, AccessError> {
        let o = offset & !3;
        let Some(rw) = writable(o) else {
            return Ok(Effects::default());
        };
        let old = self.hclk_hz();
        let mask = rw & access::payload(u32::MAX, offset, a.width);
        let before = self.reg(o);
        let mut v = (before & !mask) | (access::payload(value, offset, a.width) & mask);
        match o {
            CR => {
                let active = (self.reg(CFGR1) >> 3) & 7;
                v |= 1 << [0, 8, 16, 24][active as usize];
                for i in 0..3 {
                    if v & (1 << (24 + 2 * i)) != 0 {
                        let src = self.reg(0x28 + 4 * i) & 3;
                        if src != 0 {
                            v |= before & (1 << [0, 0, 8, 16][src as usize]);
                        }
                    }
                }
                if v & 0x18 != before & 0x18 {
                    v &= !32;
                    self.pending.remove(&(CR, 32));
                }
            }
            0x28..=0x48 => {
                let i = if o < 0x34 {
                    (o - 0x28) / 4
                } else {
                    (o - 0x34) / 8
                };
                if self.reg(CR) & (1 << (24 + 2 * i)) != 0 {
                    // Rev X: the Q gate can be set while P supplies SYSCLK.
                    // ES0565 2.2.27: clearing Q in this state is ineffective.
                    // Do not relax the dividers, source, R, or other PLLs.
                    if o != 0x28
                        || !self.params.live_pll_outputs
                        || self.reg(CFGR1) >> 3 & 7 != 3
                        || self.reg(CR) & (1 << 25) == 0
                    {
                        return Ok(Effects::default());
                    }
                    v = before | (v & (1 << 17));
                }
            }
            0x58 => {
                self.regs.insert(0x54, self.reg(0x54) & !v);
                return Ok(Effects::default());
            }
            RSR => {
                if v & (1 << 23) != 0 {
                    v = 0;
                }
            }
            BDCR => {
                // DBP protects the switched domain, not the separate LSI gate.
                if !self.backup_unlocked {
                    v = (before & !(1 << 26)) | (v & (1 << 26));
                } else if v & (1 << 16) != 0 {
                    v = (1 << 16) | (v & (3 << 26));
                } else if before & 0x300 != 0 {
                    v = (v & !0x300) | (before & 0x300);
                }
            }
            _ => (),
        }
        self.regs.insert(o, v);
        self.reconcile(a.position, old);
        if o == CR && v & 32 == 0 {
            self.schedule(CR, 5, true, 1, a.position);
        }
        Ok(Effects::default())
    }
}
