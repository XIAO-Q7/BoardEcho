//! Coordinate on the occupied cycle; endpoints are never duplicated in up/down mode.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Timer {
    pub period: u16,
    pub divisor: u8,  // raw divisor-minus-one
    pub fraction: u8, // elapsed group ticks in this PT interval
    pub value: u16,
    pub down: bool,
    pub first: bool,
    pub running: bool,
    pub reenter: bool,
}
impl Default for Timer {
    fn default() -> Self {
        Self {
            period: 255,
            divisor: 0,
            fraction: 0,
            value: 0,
            down: false,
            first: true,
            running: false,
            reenter: false,
        }
    }
}
impl Timer {
    fn cycle(&self, mode: u32) -> (u32, u32) {
        let p = u32::from(self.period);
        let v = u32::from(self.value);
        match mode {
            1 => (v, p + 1),
            2 => (p - v, p + 1),
            3 if self.down => (2 * p - v, 2 * p),
            3 => (v, 2 * p),
            _ => unreachable!(),
        }
    }
    pub fn distance(&self, mode: u32, value: u16) -> Option<u64> {
        if !self.running || mode == 0 || value > self.period {
            return None;
        }
        if self.first || self.reenter {
            return Some(1);
        }
        let (c, l) = self.cycle(mode);
        let v = u32::from(value);
        let d = |t: u32| (t + l - c + l - 1) % l + 1;
        Some(u64::from(match mode {
            2 => d(u32::from(self.period) - v),
            3 => d(v).min(d(l - v)),
            _ => d(v),
        }))
    }
    pub fn step(&mut self, mode: u32, mut ticks: u64) -> bool {
        if ticks == 0 || !self.running || mode == 0 {
            return false;
        }
        let p = u32::from(self.period);
        if self.first || self.reenter {
            self.down = mode == 2 || mode == 3 && self.reenter;
            self.value = if self.down { self.period } else { 0 };
            self.first = false;
            self.reenter = false;
            ticks -= 1;
        }
        let (coord, len) = self.cycle(mode);
        let at = (coord + (ticks % u64::from(len)) as u32) % len;
        self.down = mode == 2 || mode == 3 && at >= p;
        self.value = match mode {
            2 => p - at,
            3 if self.down => len - at,
            _ => at,
        } as u16;
        true
    }
    pub fn status(&self, mode: u32) -> u32 {
        let v = u32::from(self.value);
        let p = u32::from(self.period);
        let next = if mode == 0 {
            v
        } else if self.down {
            if v == 0 {
                p
            } else {
                v - 1
            }
        } else if v >= p {
            0
        } else {
            v + 1
        };
        next | u32::from(self.down) << 16
    }
    pub fn valid_position(&self, mode: u32) -> bool {
        self.fraction <= self.divisor
            && (!self.first || self.value == 0)
            && (mode != 1 || !self.down)
            && (mode != 2 || self.down)
    }
}
