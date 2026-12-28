//! F4/U5/H5 clock trees adapted from project chip/stm32f4.rs and stm32u5.rs.
use crate::component::*;
use std::collections::BTreeMap;
#[cfg(test)]
#[path = "rcc_tests.rs"]
mod tests;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    F4,
    U5,
    H5,
}
mod h5;
#[derive(Clone, Copy, Debug)]
pub struct RccParams {
    pub layout: Layout,
    pub f4_hsical: u8,
    pub hse_hz: u64,
    pub lsi_hz: f64,
    pub lse_hz: f64,
    pub hse_startup: u64,
    pub pll_lock: u64,
    pub lsi_startup: u64,
    /// When true delay values are microseconds, converted at oscillator enable time.
    pub physical_startup: bool,
    /// Permit enabling PLL1Q while PLL1P is driving SYSCLK (H563 Rev X).
    pub live_pll_outputs: bool,
}
impl RccParams {
    pub fn u585() -> Self {
        Self {
            layout: Layout::U5,
            f4_hsical: 0,
            hse_hz: 16_000_000,
            lsi_hz: 32000.0,
            lse_hz: 32768.0,
            hse_startup: 0,
            pll_lock: 0,
            lsi_startup: 0,
            physical_startup: false,
            live_pll_outputs: false,
        }
    }
    pub fn h5() -> Self {
        Self {
            layout: Layout::H5,
            live_pll_outputs: true,
            hse_hz: 8_000_000,
            hse_startup: 2,
            pll_lock: 45,
            lsi_startup: 80,
            physical_startup: true,
            ..Self::u585()
        }
    }
    pub fn f429() -> Self {
        Self {
            layout: Layout::F4,
            hse_hz: 8_000_000,
            ..Self::u585()
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub enum ClockSource {
    Bus(u8),
    Hclk,
    Sysclk,
    Msis,
    Msik,
    Hsi,
    Hsi48,
    Csi,
    Peripheral,
    ExternalAudio,
    Hse,
    Lsi,
    Lse,
    Pll(u8, u8),
    Mco,
    Hse32,
    Msi1024,
    Msi4,
    Hsi256,
}
#[derive(Clone, Debug)]
pub struct Rcc {
    settled: u64,
    pub params: RccParams,
    regs: BTreeMap<u32, u32>,
    reset: BTreeMap<u32, u32>,
    ready: [Option<u64>; 3],
    pending: BTreeMap<(u32, u32), u64>,
    watchdog_lsi: bool,
    pub(crate) backup_unlocked: bool,
}
const MSI_HZ: [u64; 16] = [
    48000000, 24000000, 16000000, 12000000, 4000000, 2000000, 1330000, 1000000, 3072000, 1536000,
    1024000, 768000, 400000, 200000, 133000, 100000,
];
impl Rcc {
    pub fn new(params: RccParams) -> Self {
        let mut reset: BTreeMap<_, _> = if params.layout == Layout::H5 {
            h5::RESET.iter()
        } else if params.layout == Layout::U5 {
            U5_RESET.iter()
        } else {
            F4_RESET.iter()
        }
        .copied()
        .collect();
        if params.layout == Layout::F4 {
            *reset.entry(0).or_default() |= u32::from(params.f4_hsical) << 8;
        }
        Self {
            params,
            settled: 0,
            regs: reset.clone(),
            reset,
            ready: [None; 3],
            pending: BTreeMap::new(),
            watchdog_lsi: false,
            backup_unlocked: false,
        }
    }
    pub(crate) fn pll_ready(&self, now: u64) -> bool {
        self.image(0, now) & (1 << 25) != 0
    }
    pub fn gate(&self, enr: u32, bit: u8) -> bool {
        self.reg(enr) & (1 << bit) != 0
    }
    pub fn in_reset(&self, enr: u32, bit: u8) -> bool {
        self.reg(
            enr - if self.params.layout != Layout::F4 {
                0x28
            } else {
                0x20
            },
        ) & (1 << bit)
            != 0
    }
    pub fn timer_div(&self, bus: u8) -> u32 {
        let d = self.pclk_div(u32::from(bus));
        (if match self.params.layout {
            Layout::U5 => true,
            Layout::F4 => self.reg(0x8c) & (1 << 24) == 0,
            Layout::H5 => self.reg(0x1c) & (1 << 15) == 0,
        } {
            if d == 1 {
                1
            } else {
                d / 2
            }
        } else if d <= 4 {
            1
        } else {
            d / 4
        }) as u32
    }
    pub fn hclk_hz(&self) -> u64 {
        let hp = if self.params.layout != Layout::F4 {
            self.reg(0x20) & 15
        } else {
            (self.reg(8) >> 4) & 15
        };
        self.system_hz()
            >> if hp < 8 {
                0
            } else {
                [1, 2, 3, 4, 6, 7, 8, 9][(hp - 8) as usize]
            }
    }
    pub fn system_hz(&self) -> u64 {
        if self.params.layout == Layout::H5 {
            return self.h5_sysclk();
        }
        if self.params.layout == Layout::U5 {
            return self.u5_sysclk_hz();
        }
        match self.reg(8) & 3 {
            1 => self.params.hse_hz,
            2 => {
                let c = self.reg(4);
                let m = u64::from(c & 63);
                if m < 2 {
                    0
                } else {
                    let src = if c & (1 << 22) != 0 {
                        self.params.hse_hz
                    } else {
                        16000000
                    };
                    src / m * u64::from((c >> 6) & 511) / (u64::from((c >> 16) & 3) + 1) / 2
                }
            }
            _ => 16000000,
        }
    }
    pub fn source_hz(&self, s: ClockSource) -> f64 {
        if self.params.layout == Layout::H5 {
            return self.h5_source(s);
        }
        match s {
            ClockSource::Bus(b) => self.hclk_hz() as f64 / self.pclk_div(u32::from(b)) as f64,
            ClockSource::Hclk => self.hclk_hz() as f64,
            ClockSource::Sysclk => self.system_hz() as f64,
            ClockSource::Pll(n, o) => {
                if self.params.layout != Layout::F4 && (1..=3).contains(&n) && o < 3 {
                    self.pll_hz(u32::from(n), u32::from(o))
                } else {
                    0.0
                }
            }
            _ => self.src_hz(match s {
                ClockSource::Msis => "MSIS",
                ClockSource::Msik => "MSIK",
                ClockSource::Hsi => "HSI16",
                ClockSource::Hsi48 => "HSI48",
                ClockSource::Csi | ClockSource::Peripheral | ClockSource::ExternalAudio => {
                    return 0.
                }
                ClockSource::Hse => "HSE",
                ClockSource::Lsi => "LSI",
                ClockSource::Lse => "LSE",
                ClockSource::Mco => "MCO",
                ClockSource::Hse32 => "HSE/32",
                ClockSource::Msi1024 => "MSI/1024",
                ClockSource::Msi4 => "MSI/4",
                ClockSource::Hsi256 => "HSI/256",
                _ => unreachable!(),
            }),
        }
    }
    pub fn selection(&self, offset: u32, shift: u8, width: u8) -> u32 {
        (self.reg(offset) >> shift) & ((1 << width) - 1)
    }
    pub fn software_reset(&mut self) {
        self.reset_cause(ResetCause::Software);
    }
    pub fn reset_cause(&mut self, cause: ResetCause) {
        let csr = if self.params.layout != Layout::F4 {
            0xf4
        } else {
            0x74
        };
        let flags = self.reg(csr);
        let bdcr = if self.params.layout != Layout::F4 {
            0xf0
        } else {
            0x70
        };
        let backup = self.reg(bdcr);
        let bypass = self.reg(0)
            & match self.params.layout {
                Layout::H5 => (1 << 18) | (1 << 20),
                Layout::F4 => 1 << 18,
                Layout::U5 => 0,
            };
        self.regs = self.reset.clone();
        self.regs.insert(
            csr,
            (self.reg(csr) & 0xffffff)
                | (flags & 0xfe000000)
                | (1 << match cause {
                    ResetCause::Standby => 26,
                    ResetCause::Software => 28,
                    ResetCause::IndependentWatchdog => 29,
                    ResetCause::WindowWatchdog => 30,
                })
                | (1 << 26),
        );
        self.regs.insert(bdcr, backup);
        self.regs.insert(0, self.reg(0) | bypass);
        self.ready = [None; 3];
        self.pending.clear();
        self.watchdog_lsi = false;
        self.backup_unlocked = false;
        if self.params.layout == Layout::H5 && cause != ResetCause::Standby {
            self.regs.insert(0xf0, backup & !(1 << 26 | 1 << 27));
        }
    }
    pub fn rtc_clock(&self, now: u64) -> (f64, bool) {
        let b = self.image(
            if self.params.layout != Layout::F4 {
                0xf0
            } else {
                0x70
            },
            now,
        );
        let reset = b & (1 << 16) != 0;
        if reset || b & (1 << 15) == 0 {
            return (0.0, reset);
        }
        if self.params.layout == Layout::H5 {
            let div = (self.reg(0x1c) >> 8) & 63;
            return (
                match (b >> 8) & 3 {
                    1 => self.source_hz(ClockSource::Lse),
                    2 => self.source_hz(ClockSource::Lsi),
                    3 if div >= 2 => self.source_hz(ClockSource::Hse) / div as f64,
                    _ => 0.,
                },
                false,
            );
        }
        let hz = match (b >> 8) & 3 {
            1 if b & 2 != 0 => self.params.lse_hz,
            2 if self.params.layout != Layout::F4 => self.osc_on("LSI"),
            3 if self.params.layout != Layout::F4 => self.osc_on("HSE") / 32.0,
            2 if self.image(0x74, now) & 2 != 0 => self.params.lsi_hz,
            3 if self.image(0, now) & (1 << 17) != 0 => {
                let div = (self.reg(8) >> 16) & 31;
                if div >= 2 {
                    self.params.hse_hz as f64 / f64::from(div)
                } else {
                    0.0
                }
            }
            _ => 0.0,
        };
        (hz, false)
    }
    fn image(&self, o: u32, now: u64) -> u32 {
        let v = self.reg(o);
        if self.params.layout == Layout::H5 {
            return v;
        }
        if self.params.layout != Layout::F4 {
            match o {
                0 => {
                    let mut r = v & !0x2a022424;
                    for (on, rd) in [
                        (0, 2),
                        (4, 5),
                        (8, 10),
                        (12, 13),
                        (16, 17),
                        (24, 25),
                        (26, 27),
                        (28, 29),
                    ] {
                        if v & (1 << on) != 0 {
                            r |= 1 << rd;
                        }
                    }
                    r
                }
                0x1c => (v & !12) | ((v & 3) << 2),
                0xf0 => {
                    let b = v & !((1 << 27) | (1 << 11) | 2);
                    let lse = b & 1 != 0 && self.params.lse_hz > 0.0;
                    b | if b & (1 << 26) != 0 { 1 << 27 } else { 0 }
                        | if lse { 2 } else { 0 }
                        | if lse && b & 128 != 0 { 1 << 11 } else { 0 }
                }
                _ => v,
            }
        } else {
            match o {
                0 => {
                    let mut b = v & !((1 << 1) | (1 << 17) | (1 << 25) | (1 << 27) | (1 << 29));
                    for (on, rd) in [(0, 1), (26, 27), (28, 29)] {
                        if v & (1 << on) != 0 {
                            b |= 1 << rd;
                        }
                    }
                    for (i, bit) in [(0, 17), (1, 25)] {
                        if self.ready[i].is_some_and(|t| now >= t) {
                            b |= 1 << bit;
                        }
                    }
                    b
                }
                8 => (v & !12) | ((v & 3) << 2),
                0x70 => {
                    (v & !2)
                        | if v & 1 != 0 && self.params.lse_hz > 0.0 {
                            2
                        } else {
                            0
                        }
                }
                0x74 => {
                    (v & !2)
                        | if v & 1 != 0 && self.ready[2].is_none_or(|t| now >= t) {
                            2
                        } else {
                            0
                        }
                }
                _ => v,
            }
        }
    }
    fn reg(&self, off: u32) -> u32 {
        *self.regs.get(&off).unwrap_or(&0)
    }
    fn u5_sysclk_hz(&self) -> u64 {
        const MSI: [u64; 16] = MSI_HZ;
        let icscr1 = self.reg(0x008);
        let msis = if icscr1 & (1 << 23) != 0 {
            MSI[(icscr1 >> 28) as usize & 15]
        } else {
            MSI[(self.reg(0x0f4) >> 12) as usize & 15]
        };
        let osc = |src: u32| match src {
            1 => msis,
            2 => 16_000_000,
            3 => self.params.hse_hz,
            _ => 0,
        };
        match self.reg(0x01c) & 3 {
            0 => msis,
            1 => 16_000_000,
            2 => self.params.hse_hz,
            _ => {
                let cfg = self.reg(0x028);
                let div = self.reg(0x034);
                let m = ((cfg >> 8) & 0xf) as u64 + 1;
                let n = (div & 0x1ff) as u64 + 1;
                let r = ((div >> 24) & 0x7f) as u64 + 1;
                osc(cfg & 3) / m * n / r
            }
        }
    }
    /// APB prescaler (1, 2, 4, 8, 16): PPRE1/PPRE2 in CFGR2, PPRE3 in CFGR3.
    pub fn pclk_div(&self, apb: u32) -> u64 {
        if self.params.layout == Layout::F4 {
            let p = match apb {
                1 => (self.reg(8) >> 10) & 7,
                2 => (self.reg(8) >> 13) & 7,
                _ => 0,
            };
            return if p < 4 { 1 } else { 1 << (p - 3) };
        }
        let p = match apb {
            1 => (self.reg(0x020) >> 4) & 7,
            2 => (self.reg(0x020) >> 8) & 7,
            3 if self.params.layout == Layout::H5 => (self.reg(0x20) >> 12) & 7,
            3 => (self.reg(0x024) >> 4) & 7,
            _ => 0,
        };
        if p < 4 {
            1
        } else {
            1 << (p - 3)
        }
    }
    /// MSIS (`k` = false) or MSIK range frequency: ICSCR1 range when MSIRGSEL = 1, else the
    /// CSR standby range (RM0456 11.8.2 / 11.8.50).
    fn msi_hz(&self, k: bool) -> f64 {
        let icscr1 = self.reg(0x008);
        let r = if icscr1 & (1 << 23) != 0 {
            (icscr1 >> if k { 24 } else { 28 }) & 15
        } else {
            (self.reg(0x0f4) >> if k { 8 } else { 12 }) & 15
        };
        MSI_HZ[r as usize] as f64
    }
    /// PLLn (1..3) output `o` (0 = P, 1 = Q, 2 = R): source / M * N / DIV. FRACN not modelled
    /// (integer N). P/Q/R need their output enable, except pll1_r feeding SYSCLK (`sysclk_hz`,
    /// unchanged). 0 = off.
    fn pll_hz(&self, n: u32, o: u32) -> f64 {
        let (cfg, div) = (self.reg(0x028 + 4 * (n - 1)), self.reg(0x034 + 8 * (n - 1)));
        if self.reg(0) & (1 << (24 + 2 * (n - 1))) == 0 || cfg & (1 << (16 + o)) == 0 {
            return 0.0;
        }
        let src = match cfg & 3 {
            1 => self.osc_on("MSIS"),
            2 => self.osc_on("HSI16"),
            3 => self.osc_on("HSE"),
            _ => 0.0,
        };
        let m = ((cfg >> 8) & 0xf) as f64 + 1.0;
        let nn = (div & 0x1ff) as f64 + 1.0;
        let d = ((div >> [9, 16, 24][o as usize]) & 0x7f) as f64 + 1.0;
        src / m * nn / d
    }
    /// Oscillator frequency when running, else 0 (ready flags follow the ON bits).
    fn osc_on(&self, s: &str) -> f64 {
        if self.params.layout == Layout::F4 {
            return match s {
                "HSI16" if self.reg(0) & 1 != 0 || self.reg(8) & 3 == 0 => 16e6,
                "HSE" if self.reg(0) & (1 << 16) != 0 => self.params.hse_hz as f64,
                "LSI" if self.reg(0x74) & 1 != 0 => self.params.lsi_hz,
                "LSE" if self.reg(0x70) & 1 != 0 => self.params.lse_hz,
                _ => 0.0,
            };
        }
        let cr = self.reg(0);
        let bdcr = self.reg(0x0f0);
        let on = |b: u32| cr & (1 << b) != 0;
        match s {
            // MSIS / HSI16 run whenever SYSCLK uses them (set by hardware)
            "MSIS" if on(0) || self.reg(0x01c) & 3 == 0 => self.msi_hz(false),
            "MSIK" if on(4) => self.msi_hz(true),
            "HSI16" if on(8) || self.reg(0x01c) & 3 == 1 => 16e6,
            "HSI48" if on(12) => 48e6,
            "HSE" if on(16) => self.params.hse_hz as f64,
            "LSI" if bdcr & (1 << 26) != 0 => {
                if bdcr & (1 << 28) != 0 {
                    self.params.lsi_hz / 128.0
                } else {
                    self.params.lsi_hz
                }
            }
            // LSE reaches peripherals, MCO and timer inputs only with LSESYSEN (RM0456 11.4.7;
            // measured: TIM16 TI1 = LSE and MCO = LSE give no edge without it, m2_clk)
            "LSE" if bdcr & 1 != 0 && bdcr & (1 << 7) != 0 => self.params.lse_hz,
            _ => 0.0,
        }
    }
    /// Frequency of a kernel clock source (`KSRC` name); 0 = off / not available.
    pub fn src_hz(&self, s: &str) -> f64 {
        let hclk = self.hclk_hz() as f64;
        match s {
            "HCLK" => hclk,
            "SYSCLK" => self.system_hz() as f64,
            "PCLK1" => hclk / self.pclk_div(1) as f64,
            "PCLK2" => hclk / self.pclk_div(2) as f64,
            "PCLK3" => hclk / self.pclk_div(3) as f64,
            "MCO" => self.mco_hz(),
            "HSE/32" => self.osc_on("HSE") / 32.0,
            // TIMICSEL (CCIPR1[31:29], RM0456 11.8.46): dividers only with TIMICSEL2 = 1; bit 0
            // picks MSIK for the /4 output, bit 1 MSIK for the /1024 output
            "HSI/256" | "MSI/1024" | "MSI/4" => {
                let t = self.reg(0x0e0) >> 29;
                if t & 4 == 0 {
                    return 0.0;
                }
                match s {
                    "HSI/256" => self.osc_on("HSI16") / 256.0,
                    "MSI/1024" => self.osc_on(if t & 2 != 0 { "MSIK" } else { "MSIS" }) / 1024.0,
                    _ => self.osc_on(if t & 1 != 0 { "MSIK" } else { "MSIS" }) / 4.0,
                }
            }
            _ if s.starts_with("PLL") && s.len() == 5 => {
                let n = (s.as_bytes()[3] - b'0') as u32;
                let o = match s.as_bytes()[4] {
                    b'P' => 0,
                    b'Q' => 1,
                    _ => 2,
                };
                self.pll_hz(n, o)
            }
            _ => self.osc_on(s),
        }
    }
    /// MCO output: CFGR1.MCOSEL source / MCOPRE (RM0456 11.8.6); 0 = disabled.
    fn mco_hz(&self) -> f64 {
        let c = self.reg(0x01c);
        let src = match (c >> 24) & 0xf {
            1 => "SYSCLK",
            2 => "MSIS",
            3 => "HSI16",
            4 => "HSE",
            5 => "PLL1R",
            6 => "LSI",
            7 => "LSE",
            8 => "HSI48",
            9 => "MSIK",
            _ => return 0.0,
        };
        // pll1_r on MCO: the R output itself (SYSCLK path does not need REN, MCO does)
        let hz = self.src_hz(src);
        hz / (1u32 << ((c >> 28) & 7).min(4)) as f64
    }
}
impl MmioDevice for Rcc {
    fn access_limitation(&self, o: u32, value: Option<u32>, a: Access) -> Option<AccessLimitation> {
        if self.params.layout != Layout::H5 {
            return None;
        }
        self.h5_limitation(o, value, a)
    }
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        super::access::check(o, a, 0x400)?;
        Ok(super::access::extract(
            self.image(o & !3, a.position),
            o,
            a.width,
        ))
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        self.peek(o, a)
    }
    fn write(&mut self, o: u32, v: u32, a: Access) -> Result<Effects, AccessError> {
        super::access::check(o, a, 0x400)?;
        if self.params.layout == Layout::H5 {
            return self.h5_write(o, v, a);
        }
        self.settled = a.position;
        let v = super::access::payload(v, o, a.width);
        let o = o & !3;
        let csr = if self.params.layout != Layout::F4 {
            0xf4
        } else {
            0x74
        };
        let mut v = v;
        let delay = |n| {
            if self.params.physical_startup {
                u64::try_from((u128::from(n) * u128::from(self.hclk_hz())).div_ceil(1_000_000))
                    .unwrap_or(u64::MAX)
            } else {
                n
            }
        };
        let (hse_delay, pll_delay, lsi_delay) = (
            delay(self.params.hse_startup),
            delay(self.params.pll_lock),
            delay(self.params.lsi_startup),
        );
        if self.params.layout == Layout::F4 {
            if o == 0 {
                let old = self.reg(0);
                if v & (1 << 16) == 0 {
                    self.ready[0] = None;
                } else if old & (1 << 16) == 0 {
                    self.ready[0] = a.position.checked_add(hse_delay);
                }
                if v & (1 << 24) == 0 {
                    self.ready[1] = None;
                } else if old & (1 << 24) == 0 {
                    let start = if self.reg(4) & (1 << 22) != 0 {
                        self.ready[0].unwrap_or(u64::MAX).max(a.position)
                    } else {
                        a.position
                    };
                    self.ready[1] = start.checked_add(pll_delay);
                }
                v = (v & !0xff00) | (old & 0xff00);
            }
            if o == 0x70 && v & (1 << 16) != 0 {
                v = 1 << 16;
            }
            if o == csr {
                if v & 1 == 0 {
                    self.ready[2] = None;
                } else if self.reg(o) & 1 == 0 {
                    self.ready[2] = a.position.checked_add(lsi_delay);
                }
            }
        } else if o == 0xf0 && v & (1 << 16) != 0 {
            v = 1 << 16;
        } else if matches!(o, 0x80 | 0x88) {
            // APB3RSTR has no RTC/TAMP reset (BDRST is in BDCR).
            v &= !(1 << 21);
        }
        if o == csr {
            let clear = 1
                << if self.params.layout != Layout::F4 {
                    23
                } else {
                    24
                };
            let flags = if v & clear != 0 {
                0
            } else {
                self.reg(o) & 0xfe000000
            };
            v = (v & 0xffffff & !clear) | flags;
        }
        self.regs.insert(o, v);
        Ok(Effects::default())
    }
}
impl Timed for Rcc {
    fn next_deadline(&self) -> Option<u64> {
        if self.params.layout == Layout::H5 {
            return self.pending.values().copied().min();
        }
        self.ready
            .iter()
            .flatten()
            .copied()
            .filter(|t| *t > self.settled)
            .min()
    }
    fn on_deadline(&mut self) -> Effects {
        if let Some(t) = self.next_deadline() {
            self.settled = t;
            if self.params.layout == Layout::H5 {
                self.h5_due(t);
            }
        }
        Effects::default()
    }
}
impl Resettable for Rcc {
    fn reset(&mut self, _: u64) {
        self.software_reset();
    }
}
const U5_RESET: &[(u32, u32)] = &[
    (0x000, 0x00000035),
    (0x008, 0x44000000),
    (0x00c, 0x00084210),
    (0x010, 0x00100000),
    (0x014, 0x00000000),
    (0x01c, 0x00000000),
    (0x020, 0x00006000),
    (0x024, 0x00000000),
    (0x028, 0x00000000),
    (0x02c, 0x00000000),
    (0x030, 0x00000000),
    (0x034, 0x01010280),
    (0x038, 0x00000000),
    (0x03c, 0x01010280),
    (0x040, 0x00000000),
    (0x044, 0x01010280),
    (0x048, 0x00000000),
    (0x050, 0x00000000),
    (0x054, 0x00000000),
    (0x058, 0x00000000),
    (0x060, 0x00000000),
    (0x064, 0x00000000),
    (0x068, 0x00000000),
    (0x06c, 0x00000000),
    (0x074, 0x00000000),
    (0x078, 0x00000000),
    (0x07c, 0x00000000),
    (0x080, 0x00000000),
    (0x088, 0xd0000100),
    (0x08c, 0xc0000000),
    (0x090, 0x80000000),
    (0x094, 0x80000000),
    (0x09c, 0x00000000),
    (0x0a0, 0x00000000),
    (0x0a4, 0x00000000),
    (0x0a8, 0x00000000),
    (0x0b0, 0xffffffff),
    (0x0b4, 0xffffffff),
    (0x0b8, 0xffffffff),
    (0x0bc, 0xffffffff),
    (0x0c4, 0xffffffff),
    (0x0c8, 0xffffffff),
    (0x0cc, 0xffffffff),
    (0x0d0, 0xffffffff),
    (0x0d8, 0x00000000),
    (0x0e0, 0x00000000),
    (0x0e4, 0x00000000),
    (0x0e8, 0x00000000),
    (0x0f0, 0x00000000),
    (0x0f4, 0x0c004400),
    (0x110, 0x00000000),
    (0x114, 0x00000000),
];
const F4_RESET: &[(u32, u32)] = &[
    (0x000, 0x00000083),
    (0x004, 0x24003010),
    (0x008, 0x00000000),
    (0x00c, 0x00000000),
    (0x010, 0x00000000),
    (0x014, 0x00000000),
    (0x018, 0x00000000),
    (0x020, 0x00000000),
    (0x024, 0x00000000),
    (0x030, 0x00100000),
    (0x034, 0x00000000),
    (0x038, 0x00000000),
    (0x040, 0x00000000),
    (0x044, 0x00000000),
    (0x050, 0x7eef97ff),
    (0x054, 0x000000f1),
    (0x058, 0x00000001),
    (0x060, 0xf6fec9ff),
    (0x064, 0x04777f33),
    (0x070, 0x00000000),
    (0x074, 0x0e000000),
    (0x080, 0x00000000),
    (0x084, 0x24003000),
    (0x088, 0x24003000),
    (0x08c, 0x00000000),
];
