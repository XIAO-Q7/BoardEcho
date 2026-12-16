//! Always-on comparator and deep-sleep transition latches, on the RTC slow clock.
use super::{Reset, Rtc};
const MASK: u64 = (1 << 48) - 1;
const PINS: u32 = (1 << 22) - 1;
#[derive(Clone, Copy, PartialEq, Default)]
enum Phase {
    #[default]
    Awake,
    Entering,
    Deep,
    Waking,
}
#[derive(Clone, Default, PartialEq)]
pub(super) struct Sleep {
    phase: Phase,
    // Absolute slow tick on the monotonic counter, not the modulo-48 register.
    alarm: Option<u64>,
    expired: bool,
    // Wake detection is level-sensitive. Qualify its status bitmap separately
    // on the next three slow edges, including edges after digital reset.
    capture: u8,
    candidates: u32,
}
impl Rtc {
    pub(in crate::chip::esp32s3) fn sleeping(&self) -> bool {
        self.sleep.phase != Phase::Awake
    }
    pub(in crate::chip::esp32s3) fn deep_power_down(&self) -> bool {
        self.regs[0x90 / 4] >> 31 != 0
    }
    pub(in crate::chip::esp32s3) fn supports_light_sleep(&self) -> bool {
        self.wake_mask() == 8 && (self.sleep.alarm.is_some() || self.sleep.expired)
    }
    pub(in crate::chip::esp32s3) fn ready(&self) -> bool {
        self.sleep.phase == Phase::Deep
    }
    pub(in crate::chip::esp32s3) fn sleep_timed(&self) -> bool {
        self.sleep.alarm.is_some() || self.sleeping() || self.capturing()
    }
    pub(in crate::chip::esp32s3) fn capturing(&self) -> bool {
        self.sleep.capture != 0
    }
    pub(in crate::chip::esp32s3) fn clear_status(&mut self) {
        self.sleep.capture = 0;
        self.sleep.candidates = 0;
        self.regs[0xe4 / 4] = 0;
    }
    pub(in crate::chip::esp32s3) fn slow_quanta(&self, n: u64) -> u64 {
        (60000u128 * u128::from(n) - u128::from(self.phase))
            .div_ceil(17)
            .min(u128::from(u64::MAX)) as u64
    }
    pub(in crate::chip::esp32s3) fn sleep_distance(&self) -> Option<u64> {
        let edges = self.sleep.alarm.map(|t| t - self.ticks);
        let sample = self.capturing()
            || self.sleep.phase == Phase::Entering
            || self.ready() && self.regs[0x3c / 4] >> 15 & 3 != 0;
        edges
            .into_iter()
            .chain(sample.then_some(1))
            .min()
            .map(|n| self.slow_quanta(n))
    }
    pub(in crate::chip::esp32s3) fn arm(&mut self) {
        let target = (u64::from(self.regs[2]) << 32) | u64::from(self.regs[1]);
        let dist = target.wrapping_sub(self.ticks) & MASK;
        self.sleep.alarm = Some(
            self.ticks
                + if dist == 0 || dist >= 1 << 47 {
                    1
                } else {
                    dist
                },
        );
        self.sleep.expired = false;
    }
    pub(in crate::chip::esp32s3) fn ext(&self) -> (u32, bool, bool) {
        let conf = self.regs[0x64 / 4];
        (self.regs[0xe0 / 4], conf & (1 << 30) != 0, conf >> 31 != 0)
    }
    pub(in crate::chip::esp32s3) fn wake_mask(&self) -> u32 {
        self.regs[0x3c / 4] >> 15
    }
    pub(in crate::chip::esp32s3) fn sleep_sources(
        &mut self,
        slow_edge: bool,
        ext0: bool,
        ext1: u32,
        pulses: u32,
    ) {
        if self.sleep.alarm.is_some_and(|t| t <= self.ticks) {
            self.sleep.alarm = None;
            self.sleep.expired = true;
            self.raw |= 1 << 10;
        }
        if slow_edge && self.capturing() {
            self.sleep.candidates &= ext1;
            self.sleep.capture -= 1;
            if !self.capturing() {
                self.regs[0xe4 / 4] = self.sleep.candidates;
                self.sleep.candidates = 0;
            }
        }
        let entering = self.sleep.phase == Phase::Entering;
        if entering && slow_edge {
            self.sleep.phase = Phase::Deep;
        }
        if !self.ready() {
            return;
        }
        let mut sources = pulses;
        if slow_edge {
            if ext1 != 0 {
                sources |= 2;
            }

            sources |= u32::from(ext0);
            if self.sleep.expired {
                sources |= 8;
            }
        }
        let reject = sources & (self.regs[0x68 / 4] >> 12) & 0x3ffff;
        if entering
            && reject != 0
            && self.regs[0x68 / 4] & (1 << if self.deep_power_down() { 31 } else { 30 }) != 0
        {
            self.regs[0x128 / 4] = reject;
            self.regs[6] = (self.regs[6] & !(1 << 31)) | 1 << 30;
            self.raw |= 2;
            self.sleep.phase = Phase::Awake;
        } else if sources & self.wake_mask() != 0 {
            if sources & self.wake_mask() & 2 != 0 {
                self.regs[0xe4 / 4] = 0;
                self.sleep.capture = 3;
                self.sleep.candidates = ext1;
            }
            self.regs[0x130 / 4] = sources & self.wake_mask();
            self.regs[6] = (self.regs[6] & !(1 << 31)) | 1 << 29;
            self.raw |= 1;
            if self.deep_power_down() {
                self.sleep.phase = Phase::Waking;
                self.pending.push(Reset::DeepWake);
            } else {
                self.sleep.phase = Phase::Awake;
            }
        }
    }
    pub(in crate::chip::esp32s3) fn finish_sleep(&mut self) {
        self.sleep.phase = Phase::Awake;
        self.sleep.expired = false;
        self.regs[6] &= !(1 << 31);
        // Power-cycle digital reset/stall lines before the reset-vector fetch.
        self.regs[0] &= !15;
        self.regs[0xbc / 4] = 0;
    }
    pub(in crate::chip::esp32s3) fn low_power(&self) -> u32 {
        match self.sleep.phase {
            Phase::Awake => 1 << 27,
            Phase::Entering => 1 << 26,
            Phase::Deep => 1 << 26 | 1 << 22 | 1 << 19,
            Phase::Waking => 1 << 21,
        }
    }
    #[cfg(test)]
    pub(in crate::chip::esp32s3) fn set_ticks(&mut self, t: u64) {
        self.ticks = t
    }
    pub(in crate::chip::esp32s3) fn valid_sleep(&self) -> bool {
        self.phase < 60000
            && self.fast_div < 8
            && self.latch <= MASK
            && self.regs[2] <= 65535
            && self.regs[3] & !0x38000000 == 0
            && self.regs[6] & !0xe0400000 == 0
            && self.raw >> 21 == 0
            && super::CONFIG
                .iter()
                .all(|&(off, reset, rw)| (self.regs[off / 4] ^ reset) & !rw == 0)
            && self
                .sleep
                .alarm
                .is_none_or(|t| t > self.ticks && t - self.ticks < 1 << 47)
            && self.sleep.capture <= 3
            && self.sleep.candidates & !PINS == 0
            && (self.capturing() || self.sleep.candidates == 0)
            && self.regs[0xe4 / 4] & !PINS == 0
            && self.regs[0xe0 / 4] & !PINS == 0
            && self.regs[0x130 / 4] >> 17 == 0
            && self.regs[0x128 / 4] >> 18 == 0
            && (self.regs[6] >> 31 != 0)
                == matches!(self.sleep.phase, Phase::Entering | Phase::Deep)
            && self
                .pending
                .iter()
                .filter(|&&r| r == Reset::DeepWake)
                .count()
                == usize::from(self.sleep.phase == Phase::Waking)
    }
    #[cfg(test)]
    pub(in crate::chip::esp32s3) fn corrupt_sleep(&mut self, n: usize) {
        match n {
            0 => self.phase = 60000,
            1 => self.latch = MASK + 1,
            2 => self.regs[2] = 1 << 16,
            3 => self.sleep.alarm = Some(self.ticks),
            4 => self.sleep.capture = 4,
            5 => self.sleep.candidates = 1,
            6 => self.regs[0xe4 / 4] |= 1 << 22,
            7 => self.regs[0x130 / 4] |= 1 << 17,
            8 => self.pending.push(Reset::DeepWake),
            9 => self.regs[6] |= 1 << 31,
            10 => self.regs[3] |= 1 << 31,
            _ => unreachable!(),
        }
    }
    pub(super) fn state_write(&mut self, v: u32) -> bool {
        if v >> 31 != 0 && !self.deep_power_down() && !self.supports_light_sleep() {
            return false;
        }
        if v & 2 != 0 {
            self.regs[0x128 / 4] = 0;
        }
        // SW_CPU_INT (bit 0) is a strobe. A coprocessor read/modify/write
        // echoes SLEEP_EN while asleep; it must not restart sleep entry.
        let asleep = matches!(self.sleep.phase, Phase::Entering | Phase::Deep);
        self.regs[6] = v & 0xe0400000 | u32::from(asleep) << 31;
        if v >> 31 != 0 && self.sleep.phase == Phase::Awake {
            self.sleep.phase = Phase::Entering;
        }
        true
    }
    pub(super) fn clear_timer(&mut self) {
        self.sleep.expired = false;
    }
}
