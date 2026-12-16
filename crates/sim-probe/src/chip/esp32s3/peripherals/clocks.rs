//! Functional clock domains for the 40-MHz crystal board. Virtual time uses
//! integer 480-MHz quanta so the supported PLL ratios have no rounding drift.
//! RC_FAST and invalid source combinations are outside this calibrated profile.
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Copy, Debug)]
pub(in crate::chip::esp32s3) struct Tree {
    sys: u32,
    cpu: u32,
    phase: u64,
    pub(in crate::chip::esp32s3) time: u64,
}
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Copy)]
pub(in crate::chip::esp32s3) struct Tick {
    pub apb48: i64,
    pub xtal48: i64,
    pub system_ticks: u64,
}
impl Tree {
    pub(in crate::chip::esp32s3) fn cold() -> Self {
        Self {
            sys: 1,
            cpu: 0xc,
            phase: 0,
            time: 0,
        }
    }
    pub(in crate::chip::esp32s3) fn download() -> Self {
        // ROM UART download hands off on undivided XTAL. The PLL selector
        // is dormant until the guest changes SOC_CLK_SEL.
        Self {
            sys: 0xa8000,
            ..Self::cold()
        }
    }
    pub(in crate::chip::esp32s3) fn ram() -> Self {
        Self {
            sys: 0x400,
            cpu: 0xd,
            phase: 0,
            time: 0,
        }
    }
    pub(in crate::chip::esp32s3) fn read(&self, off: u64) -> Option<u32> {
        match off {
            0x60 => Some(self.sys),
            0x10 => Some(self.cpu),
            _ => None,
        }
    }
    fn valid(sys: u32, cpu: u32) -> bool {
        match (sys >> 10) & 3 {
            0 => true,
            1 => cpu & 3 <= 1 || (cpu & 3 == 2 && cpu & 4 != 0),
            _ => false,
        }
    }
    pub(in crate::chip::esp32s3) fn write(&mut self, off: u64, v: u32) -> bool {
        let (sys, cpu) = match off {
            0x60 => ((self.sys & !0xfff) | (v & 0xfff), self.cpu),
            0x10 => (self.sys, v & 255),
            _ => return false,
        };
        if !Self::valid(sys, cpu) {
            return false;
        }
        self.sys = sys;
        self.cpu = cpu;
        true
    }
    pub(in crate::chip::esp32s3) fn pll_d2_period(&self) -> u64 {
        if self.cpu & 4 != 0 {
            2
        } else {
            3
        }
    }
    pub(in crate::chip::esp32s3) fn apb_period(&self) -> u64 {
        if self.sys >> 10 & 3 == 1 {
            6
        } else {
            self.delta()
        }
    }
    pub(in crate::chip::esp32s3) fn delta(&self) -> u64 {
        if self.sys >> 10 & 3 == 1 {
            [6, 3, 2][(self.cpu & 3) as usize]
        } else {
            12 * u64::from(1 + (self.sys & 1023))
        }
    }
    pub(in crate::chip::esp32s3) fn until_systicks(&self, ticks: u64) -> u64 {
        (ticks * 30 - self.phase).div_ceil(self.delta())
    }
    pub(in crate::chip::esp32s3) fn round(&mut self) -> Tick {
        self.advance(1)
    }
    pub(in crate::chip::esp32s3) fn advance(&mut self, n: u64) -> Tick {
        let pll = self.sys >> 10 & 3 == 1;
        let delta = self.delta() * n;
        // XTAL path: APB follows divided CPU; PLL path: APB is 80 MHz.
        let apb48 = if pll { delta * 8 } else { 48 * n };
        self.elapsed(delta, apb48)
    }
    // A digital wake resets the tree to the cold XTAL/2 configuration.
    pub(in crate::chip::esp32s3) fn wake_tail(&mut self, delta: u64) -> Tick {
        debug_assert_eq!(self.delta(), 24);
        self.elapsed(delta, delta * 2)
    }
    pub(in crate::chip::esp32s3) fn partial(&mut self, delta: u64) -> Tick {
        self.elapsed(delta, delta * 48 / self.apb_period())
    }
    fn elapsed(&mut self, delta: u64, apb48: u64) -> Tick {
        self.time += delta;
        self.phase += delta;
        let system_ticks = self.phase / 30;
        self.phase %= 30;
        Tick {
            apb48: apb48 as i64,
            xtal48: (delta * 4) as i64,
            system_ticks,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clock_epochs_preserve_fractional_phase() {
        let mut t = Tree::ram();
        for _ in 0..9 {
            let q = t.round();
            assert_eq!((q.apb48, q.xtal48, q.system_ticks), (24, 12, 0));
        }
        assert!(t.write(0x60, 0));
        let q = t.round();
        assert_eq!((q.apb48, q.xtal48, q.system_ticks), (48, 48, 1));
        assert_eq!(t.phase, 9);
        assert!(!t.write(0x60, 3 << 10));
        assert_eq!(t.read(0x60), Some(0));
        assert!(t.write(0x10, 0xe));
        assert!(t.write(0x60, 1 << 10));
        let q = t.round();
        assert_eq!((q.apb48, q.xtal48), (16, 8));
    }
    #[test]
    fn crystal_divider_can_span_multiple_systimer_ticks() {
        let mut t = Tree::cold();
        assert_eq!(t.read(0x60), Some(1));
        assert!(t.write(0x60, 9));
        let q = t.round();
        assert_eq!((q.apb48, q.xtal48, q.system_ticks), (48, 480, 4));
    }
}
