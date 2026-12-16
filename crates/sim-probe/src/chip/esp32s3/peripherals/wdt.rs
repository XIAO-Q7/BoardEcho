//! Digital watchdogs count their input clock, including the flash boot interval.
//! Expiry is sampled before CPU MMIO at the same virtual instant.
use crate::chip::esp32s3::reset::Reset;
const KEY: u32 = 0x50d83aa1;
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone)]
pub(in crate::chip::esp32s3) struct Wdt {
    rtc: bool,
    download: bool,
    delay_sel: u32,
    cfg: u32,
    prescale: u32,
    holds: [u32; 4],
    key: u32,
    stage: usize,
    count: u64,
}
impl Wdt {
    pub(in crate::chip::esp32s3) fn rtc() -> Self {
        Self {
            rtc: true,
            download: false,
            delay_sel: super::efuse::wdt_delay_sel(),
            cfg: 0x13214,
            prescale: 1,
            holds: [200000, 80000, 4095, 4095],
            key: KEY,
            stage: 0,
            count: 0,
        }
    }
    pub(in crate::chip::esp32s3) fn main(boot: bool) -> Self {
        Self {
            rtc: false,
            download: false,
            delay_sel: 0,
            cfg: 0x48000 | (u32::from(boot) << 14),
            prescale: 1,
            holds: [26000000, 0x7ffffff, 0xfffff, 0xfffff],
            key: KEY,
            stage: 0,
            count: 0,
        }
    }
    pub(in crate::chip::esp32s3) fn download_handoff(&mut self) {
        self.download = true;
        // Both timer groups expose FLASHBOOT_MOD_EN in the UART loader.
        // This bit does not request a flash boot in download mode.
        if !self.rtc {
            self.cfg |= 1 << 14;
        }
    }
    fn boot(&self) -> bool {
        !self.download && self.cfg & (1 << if self.rtc { 12 } else { 14 }) != 0
    }
    fn running(&self) -> bool {
        self.boot() || self.cfg >> 31 != 0
    }
    fn feed(&mut self) {
        self.count = 0;
        self.stage = 0;
    }
    // Register indices match MWDT; RWDT does not have the prescale register.
    pub(in crate::chip::esp32s3) fn read(&self, i: usize) -> Option<u32> {
        Some(match i {
            0 => self.cfg,
            1 if !self.rtc => self.prescale << 16,
            2..=5 => self.holds[i - 2],
            6 => 0,
            7 => self.key,
            _ => return None,
        })
    }
    pub(in crate::chip::esp32s3) fn write(&mut self, i: usize, v: u32) -> bool {
        if i == 7 {
            self.key = v;
            return true;
        }
        if i > 6 || (i == 1 && self.rtc) {
            return false;
        }
        if self.key != KEY {
            return true;
        }
        match i {
            0 => {
                if self.rtc && (0..4).any(|s| (v >> (28 - 3 * s)) & 7 > 4) {
                    return false;
                }
                let old = self.running();
                self.cfg = if self.rtc { v } else { v & 0xff9ff000 };
                if old != self.running() {
                    self.feed()
                }
            }
            1 => self.prescale = v >> 16,
            2..=5 => self.holds[i - 2] = v,
            6 if !self.rtc || v >> 31 != 0 => self.feed(),
            _ => (),
        }
        true
    }
    pub(in crate::chip::esp32s3) fn reset_action(
        &self,
        action: u32,
        group: usize,
    ) -> Option<Reset> {
        match action {
            2 => {
                let targets = self.cfg >> if self.rtc { 10 } else { 12 };
                let mask = ((targets & 1) << 1 | (targets >> 1 & 1)) as u8;
                (mask != 0).then_some(Reset::Cpu {
                    mask,
                    cause: if self.rtc { 13 } else { [11, 17][group] },
                })
            }
            3 => Some(Reset::Core(if self.rtc { 9 } else { [7, 8][group] })),
            4 if self.rtc => Some(Reset::System(16)),
            _ => None,
        }
    }
    fn limit(&self) -> u64 {
        let scale = if self.rtc {
            if self.stage == 0 {
                2 << self.delay_sel
            } else {
                1
            }
        } else {
            u64::from(self.prescale.max(1))
        };
        (u64::from(self.holds[self.stage]) * scale).max(1)
    }
    pub(in crate::chip::esp32s3) fn remaining(&self) -> Option<u64> {
        self.running()
            .then(|| self.limit().saturating_sub(self.count).max(1))
    }
    pub(in crate::chip::esp32s3) fn tick(&mut self, edges: u64) -> Option<u32> {
        if edges == 0 || !self.running() {
            return None;
        }
        self.count += edges;
        if self.count < self.limit() {
            return None;
        }
        let action = if self.boot() {
            if self.rtc {
                4
            } else {
                3
            }
        } else if self.rtc {
            (self.cfg >> (28 - 3 * self.stage)) & 7
        } else {
            (self.cfg >> (29 - 2 * self.stage)) & 3
        };
        self.count = 0;
        self.stage = (self.stage + 1) % 4;
        Some(action)
    }
}
// Board analog watchdog: 900 ms nominal timeout, request 100 ms before reset (TRM 13.3).
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone)]
pub(in crate::chip::esp32s3) struct Swd {
    download: bool,
    cfg: u32,
    key: u32,
    age: u64,
}
impl Default for Swd {
    fn default() -> Self {
        Self {
            cfg: 300 << 18,
            download: false,
            key: 0x8f1d312a,
            age: 0,
        }
    }
}
impl Swd {
    // Functional hand-off model: the observed loader state does not produce
    // the power-on SWD timeout. A protected guest configuration takes over.
    pub(in crate::chip::esp32s3) fn download_handoff(&mut self) {
        self.download = true;
    }
    pub(in crate::chip::esp32s3) fn latch_reset(&mut self) {
        self.cfg |= 1;
    }
    pub(in crate::chip::esp32s3) fn read(&self, key: bool) -> u32 {
        if key {
            self.key
        } else {
            self.cfg
        }
    }
    pub(in crate::chip::esp32s3) fn write(&mut self, key: bool, v: u32) {
        if key {
            self.key = v
        } else if self.key == 0x8f1d312a {
            if (v ^ self.cfg) & 0xcffe0000 != 0 {
                self.download = false;
            }
            let mut flags = self.cfg & 3;
            if v & (1 << 28) != 0 {
                flags &= !1
            }
            if v & (1 << 29 | 1 << 30) != 0 || (v >> 31 != 0 && flags & 2 != 0) {
                self.age = 0;
                flags &= !2
            }
            self.cfg = (v & 0xcffe0000) | flags;
        }
    }
    pub(in crate::chip::esp32s3) fn remaining(&self) -> Option<u64> {
        (!self.download && self.cfg & (1 << 30) == 0).then(|| {
            (if self.cfg & 2 == 0 {
                384000000u64
            } else {
                432000000
            })
            .saturating_sub(self.age)
            .max(1)
        })
    }
    pub(in crate::chip::esp32s3) fn tick(&mut self, q: u64) -> Option<u32> {
        if self.download || self.cfg & (1 << 30) != 0 {
            return None;
        }
        self.age += q;
        if self.age >= 432000000 {
            self.cfg |= 1;
            self.age = 0;
            self.cfg &= !2;
            return Some(2);
        }
        if self.age >= 384000000 && self.cfg & 2 == 0 {
            if self.cfg >> 31 != 0 {
                self.age = 0
            } else {
                self.cfg |= 2;
                return Some(1);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn flashboot_handoff_keys_and_deadlines() {
        for (mut w, boot, irq, scale) in [
            (Wdt::rtc(), 1 << 12, 1 << 28, 2),
            (Wdt::main(true), 1 << 14, 1 << 29, 3),
        ] {
            assert_ne!(w.read(0).unwrap() & boot, 0);
            assert!(w.remaining().is_some());
            assert!(w.write(7, 123));
            assert!(w.write(0, 0));
            assert!(w.remaining().is_some());
            assert!(w.write(7, KEY));
            assert!(w.write(0, 0));
            assert_eq!(w.remaining(), None);
            if !w.rtc {
                assert!(w.write(1, scale << 16))
            }
            assert!(w.write(2, 7));
            assert!(w.write(0, 1 << 31 | irq));
            let n = u64::from(scale * 7);
            assert_eq!(w.tick(n - 1), None);
            assert!(w.write(6, u32::MAX));
            assert_eq!(w.remaining(), Some(n));
            assert_eq!(w.read(6), Some(0));
            assert!(w.write(7, 0));
            assert_eq!(w.tick(n - 1), None);
            assert!(w.write(6, u32::MAX));
            assert_eq!(w.tick(1), Some(1));
        }
    }
    #[test]
    fn super_watchdog_request_auto_feed_and_relock() {
        let mut w = Swd::default();
        w.write(true, KEY);
        w.write(false, 1 << 31);
        assert_eq!(w.tick(384000000), Some(1));
        w.write(true, 0x8f1d312a);
        w.write(false, 1 << 31); // enabling auto-feed services the outstanding request
        assert_eq!(w.read(false) & (1 << 29 | 2), 0);
        w.write(true, 0);
        w.write(false, 0);
        assert_eq!(w.tick(384000000), None);
        assert_eq!(w.remaining(), Some(384000000));
    }
}

#[cfg(test)]
mod stages {
    use super::*;
    #[test]
    fn download_preserves_boot_bits_but_explicit_watchdogs_still_expire() {
        for mut w in [Wdt::main(true), Wdt::main(false), Wdt::rtc()] {
            w.download_handoff();
            assert_eq!(w.read(0), Some(if w.rtc { 0x13214 } else { 0x4c000 }));
            assert_eq!(w.remaining(), None);
            assert_eq!(w.tick(80_000_000), None);
            w.write(2, 11);
            w.write(0, (1 << 31) | (3 << if w.rtc { 28 } else { 29 }));
            let n = w.remaining().unwrap();
            assert_eq!(w.tick(n - 1), None);
            assert_eq!(w.tick(1), Some(3));
        }
        let mut swd = Swd::default();
        swd.download_handoff();
        assert_eq!(swd.tick(480_000_000), None);
        swd.write(false, 1 << 30);
        swd.write(false, 0);
        assert_eq!(swd.tick(384_000_000), Some(1));
        assert_eq!(swd.tick(48_000_000), Some(2));
    }
    #[test]
    fn only_rtc_stage_zero_scales_with_efuse() {
        for sel in 0..4 {
            let mut w = Wdt::rtc();
            w.delay_sel = sel;
            w.write(2, 7);
            w.write(3, 5);
            w.write(0, 1 << 31 | 1 << 28);
            let edges = 7 << (sel + 1);
            assert_eq!(w.tick(edges - 1), None);
            assert_eq!(w.tick(1), Some(1));
            assert_eq!(w.remaining(), Some(5));
        }
    }
    #[test]
    fn cpu_action_selects_enabled_targets_and_instance_specific_cause() {
        for (mut w, id, shift, cause) in [
            (Wdt::rtc(), 0, 10, 13),
            (Wdt::main(true), 0, 12, 11),
            (Wdt::main(false), 1, 12, 17),
        ] {
            for (bits, mask) in [(0, 0), (1, 2), (2, 1), (3, 3)] {
                w.write(0, bits << shift);
                assert_eq!(
                    w.reset_action(2, id),
                    (mask != 0).then_some(Reset::Cpu { mask, cause })
                );
            }
        }
    }
}
