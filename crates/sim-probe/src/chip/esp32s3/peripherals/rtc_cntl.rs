//! RTC digital domain for the awake 40 MHz crystal, nominal 136 kHz RC_SLOW board.
mod sleep;
use super::wdt::{Swd, Wdt};
use crate::chip::esp32s3::reset::Reset;
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone)]
pub(in crate::chip::esp32s3) struct Rtc {
    regs: [u32; 128],
    pub(in crate::chip::esp32s3) wdt: Wdt,
    pub(in crate::chip::esp32s3) swd: Swd,
    pub(in crate::chip::esp32s3) phase: u64,
    sleep: sleep::Sleep,
    fast_div: u32,
    ticks: u64,
    latch: u64,
    raw: u32,
    pub(in crate::chip::esp32s3) touch_irq: bool,
    pub(in crate::chip::esp32s3) pending: Vec<Reset>,
}
impl Default for Rtc {
    fn default() -> Self {
        let mut r = Self {
            regs: [0; 128],
            wdt: Wdt::rtc(),
            swd: Default::default(),
            phase: 0,
            sleep: Default::default(),
            fast_div: 3,
            ticks: 0,
            latch: 0,
            raw: 0,
            touch_irq: false,
            pending: vec![],
        };
        for &(off, reset, _) in CONFIG {
            r.regs[off / 4] = reset
        }
        r.regs[0x38 / 4] = 0x3041;
        r
    }
}
// Reset values and writable fields in the supported RTC power profiles.
const CONFIG: &[(usize, u32, u32)] = &[
    (0x0, 0x1C00A000, 0x1f83ffcf), // OPTIONS0
    (0x3c, 12 << 15, 0xffff8000),
    (0x64, 0, 0xe0000000),
    (0x68, 0, 0xfffff000),
    (0x1c, 0x28140403, 0xffffffff), // TIMER1
    (0x20, 0x01080000, 0xffff8000), // TIMER2
    (0x24, 0x14160A08, 0xffffffff), // TIMER3
    (0x28, 0x10200A08, 0xffffffff), // TIMER4
    (0x2c, 0x00008000, 0xff00),     // TIMER5
    (0x30, 0x10200A08, 0xffffffff), // TIMER6
    (0x34, 0x00440000, 0xdfdc0000), // ANA_CONF
    (0x40, 0, 0x1fffff),            // INT_ENA_RTC
    (0x74, 0x1158321C, 0xfffff7fe), // CLK_CONF
    (0x78, 0x00400000, 0xffc00000), // SLOW_CLK_CONF
    (0x7c, 0x0AB0BE0A, 0xfffffeff), // SDIO_CONF
    (0x80, 0x00010800, 0x3ffffc00), // BIAS_CONF
    (0x84, 0xA0000000, 0xf03fc080), // RTC
    (0x88, 0x00000925, 0x3c0fff),   // PWC
    (0x8c, 0, 0x0fff_ffff),         // REGULATOR_DRV_CTRL, four sleep/monitor drive fields
    (0x90, 0x00545010, 0xf87e7818), // DIG_PWC
    (0x94, 0xAA805080, 0xffc0fb80), // DIG_ISO
    (0xbc, 0, 0xfff00000),          // SW_CPU_STALL: PRO/APP C1 fields
    (0xe8, 0x43FF0010, 0x5ffffff0), // BROWN_OUT
    (0x120, 0, 0x180000),           // awake internal PHY selector override
    (0x144, 0, 0xfc000000),         // PG_CTRL
    (0x1fc, 0x02101271, 0x7e000),   // digital regulator slave power
    (0x60, 0x66c80, 0x10080),       // disconnected external crystal, pad power and force
    (0x148, 0x00000007, 0x7),       // FIB_SEL
];
impl Rtc {
    pub(in crate::chip::esp32s3) fn stalled(&self, core: usize) -> bool {
        let c0 = self.regs[0] >> [2, 0][core] & 3;
        let c1 = self.regs[0xbc / 4] >> [26, 20][core] & 63;
        self.sleeping() || c1 << 2 | c0 == 0x86
    }
    pub(in crate::chip::esp32s3) fn record(&mut self, reset: Reset) {
        for i in 0..2 {
            if reset.cpus() & (1 << i) != 0 {
                let shift = i * 6;
                let reg = &mut self.regs[0x38 / 4];
                *reg = (*reg & !(63 << shift)) | (u32::from(reset.cause()) << shift);
                if reset != Reset::Chip {
                    *reg |= 1 << (14 + i);
                }
            }
        }
        if reset == Reset::System(0x12) {
            self.swd.latch_reset();
        }
    }
    pub(in crate::chip::esp32s3) fn clk(&self) -> u32 {
        self.regs[0x74 / 4]
    }
    pub(in crate::chip::esp32s3) fn ulp_clk(&self) -> u32 {
        (self.clk() & !0x7000) | (self.fast_div << 12)
    }
    pub(in crate::chip::esp32s3) fn slow_clock_update_pending(&self) -> bool {
        self.regs[0x78 / 4] >> 31 != 0
    }
    pub(in crate::chip::esp32s3) fn pll_power(&self) -> bool {
        self.regs[0] & 0x500 == 0
    }
    pub(in crate::chip::esp32s3) fn latch_adc(&mut self, bits: u32) {
        self.raw |= bits
    }
    // Interrupt status and sleep wake sources use different bit assignments.
    pub(in crate::chip::esp32s3) fn cocpu_interrupt(&mut self, trap: bool) -> u32 {
        self.raw |= 1 << if trap { 17 } else { 13 };
        1 << if trap { 13 } else { 11 }
    }
    fn touch_update(&mut self) {
        #[cfg(test)]
        crate::chip::esp32s3::p8_idle_controls::work(77);
        self.touch_irq = self.raw & self.regs[16] & super::touch::IRQ != 0
    }
    pub(in crate::chip::esp32s3) fn latch_touch(&mut self, bits: u32) {
        if bits & !self.raw != 0 {
            self.raw |= bits;
            self.touch_update()
        }
    }
    pub(in crate::chip::esp32s3) fn irq(&self) -> bool {
        self.touch_irq || self.raw & self.regs[16] & !super::touch::IRQ != 0
    }
    pub(in crate::chip::esp32s3) fn tick(&mut self, q: u64) {
        self.phase += q * 17;
        let edges = self.phase / 60000;
        self.phase %= 60000;
        self.ticks += edges;
        if edges != 0 {
            self.regs[0x78 / 4] &= !(1 << 31)
        }
        match self.wdt.tick(edges) {
            Some(1) => self.raw |= 8,
            Some(action @ 2..) => self.pending.extend(self.wdt.reset_action(action, 0)),
            _ => (),
        }
        match self.swd.tick(q) {
            Some(1) => self.raw |= 1 << 15,
            // Factory reset wiring, or the software-selected reset path (IDF
            // bootloader_ana_super_wdt_reset_config clears BYPASS to enable).
            Some(2) if self.regs[0x148 / 4] & 4 != 0 || self.swd.read(false) & (1 << 17) == 0 => {
                self.pending.push(Reset::System(0x12));
            }
            _ => (),
        }
    }
    pub(in crate::chip::esp32s3) fn read(&self, off: u64) -> Option<u32> {
        let n = off as usize / 4;
        Some(match off {
            4 | 8 | 0xc | 0x18 | 0xe0 | 0xe4 | 0x128 | 0x130 => self.regs[n],
            0xd0 => self.low_power(),
            0x10 => self.latch as u32,
            0x14 => (self.latch >> 32) as u32 & 0xffff,
            0x38 | 0x50..=0x5c | 0xc0..=0xcc => self.regs[n],
            0x44 => self.raw,
            0x48 => self.raw & self.regs[16],
            0x4c | 0x138 | 0x13c => 0,
            0x98 => self.wdt.read(0)?,
            0x9c..=0xb0 => self.wdt.read(n - 0x9c / 4 + 2)?,
            0xb4 | 0xb8 => self.swd.read(off == 0xb8),
            _ if CONFIG.iter().any(|&(a, _, _)| a == off as usize) => self.regs[n],
            _ => return None,
        })
    }
    pub(in crate::chip::esp32s3) fn write(&mut self, off: u64, v: u32) -> bool {
        let n = off as usize / 4;
        match off {
            4 => self.regs[n] = v,
            8 => {
                self.regs[n] = v & 65535;
                if v & (1 << 16) != 0 {
                    self.arm();
                }
            }
            0x18 => return self.state_write(v),
            0xe0 => {
                self.regs[n] = v & 0x3fffff;
                if v & (1 << 22) != 0 {
                    self.clear_status();
                }
            }
            0xc => {
                if v >> 31 != 0 {
                    self.latch = self.ticks & ((1 << 48) - 1)
                }
                self.regs[n] = v & 0x38000000
            }
            0x38 => {
                self.regs[n] = (self.regs[n] & !0x030c3000) | (v & 0x030c3000);
                self.regs[n] &= !((v & 0x00c30000) >> 2)
            }
            0x44 => {
                if (self.raw ^ v) & !(1 << 20) != 0 {
                    return false;
                }
                if self.raw != v {
                    self.raw = self.raw & !(1 << 20) | v & (1 << 20);
                    self.touch_update()
                }
            }
            0x4c => {
                if v & (1 << 10) != 0 {
                    self.clear_timer();
                }
                let changed = self.raw & v;
                self.raw &= !v;
                if changed & super::touch::IRQ != 0 {
                    self.touch_update()
                }
            }
            0x40 | 0x138 | 0x13c => {
                let old = self.regs[16];
                self.regs[16] = match off {
                    0x138 => old | v & 0x1fffff,
                    0x13c => old & !v,
                    _ => v & 0x1fffff,
                };
                if (old ^ self.regs[16]) & self.raw & super::touch::IRQ != 0 {
                    self.touch_update()
                }
            }
            0x50..=0x5c | 0xc0..=0xcc => self.regs[n] = v,
            0x98 => return self.wdt.write(0, v),
            0x9c..=0xb0 => return self.wdt.write(n - 0x9c / 4 + 2, v),
            0xb4 | 0xb8 => self.swd.write(off == 0xb8, v),
            0 => {
                if v & 0x60000000 != 0 {
                    return false;
                }
                let mask = (((v >> 5) & 1) | ((v >> 3) & 2)) as u8;
                if v >> 31 != 0 {
                    self.pending.push(Reset::Core(3))
                } else if mask != 0 {
                    self.pending.push(Reset::Cpu { mask, cause: 12 })
                }
                self.regs[0] = (self.regs[0] & !CONFIG[0].2) | (v & CONFIG[0].2);
            }
            0x120 if v & !0x180000 != 0 => return false,
            0x74 if v >> 30 != 0 => return false, // off-board slow sources not selected on this board
            0x74 => {
                self.regs[n] = (self.regs[n] & !0xfffff7fe) | (v & 0xfffff7fe);
                if v & 8 != 0 {
                    self.fast_div = v >> 12 & 7;
                }
            }
            0x88 if v & ((1 << 18) | (1 << 21) | 2) != 0 => return false,
            0x94 if v & ((1 << 30) | (1 << 15) | (1 << 13)) != 0 => return false,
            _ => {
                let Some(&(_, _, mask)) = CONFIG.iter().find(|&&(a, _, _)| a == off as usize)
                else {
                    return false;
                };
                self.regs[n] = (self.regs[n] & !mask) | (v & mask)
            }
        }
        true
    }
}
