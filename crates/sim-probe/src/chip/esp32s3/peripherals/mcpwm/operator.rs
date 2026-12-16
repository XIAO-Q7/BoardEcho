//! Generator -> dead time -> carrier -> fault override. Delay counters are in
//! their selected clock's ticks. Carrier windows have an asynchronous q origin.
#[derive(Default, Clone, Copy, PartialEq, Debug)]
pub(super) struct Delay {
    pub input: bool,
    pub level: bool,
    pub left: u32,
    pub loaded: u32,
}
impl Delay {
    fn feed(&mut self, input: bool, rising: bool, length: u16, enabled: bool) {
        if !enabled || input != rising {
            self.level = input;
            self.left = 0;
        } else if self.left == 0 && self.level != input {
            self.loaded = u32::from(length) + 1;
            self.left = self.loaded;
        }
        self.input = input;
    }
    fn advance(&mut self, ticks: u64) {
        if self.left != 0 {
            self.left = self
                .left
                .saturating_sub(ticks.min(u64::from(u32::MAX)) as u32);
            if self.left == 0 {
                self.level = self.input;
            }
        }
    }
}
#[derive(Default, Clone, Copy, PartialEq, Debug)]
pub(super) enum Carrier {
    #[default]
    Closed,
    First(u64),
    Low(u64),
    High(u64),
    Silent,
}
impl Carrier {
    pub fn remaining(self) -> Option<u64> {
        match self {
            Self::First(n) | Self::High(n) | Self::Low(n) => Some(n),
            _ => None,
        }
    }
    fn elapse(&mut self, dq: u64, cfg: u32, g: u64) {
        let unit = g * u64::from(1 + (cfg >> 1 & 15));
        let duty = u64::from(cfg >> 5 & 7);
        *self = match *self {
            Self::First(n) | Self::High(n) if n == dq => {
                if duty == 0 {
                    Self::Silent
                } else {
                    Self::Low((8 - duty) * unit)
                }
            }
            Self::Low(n) if n == dq => Self::High(duty * unit),
            Self::First(n) => Self::First(n - dq),
            Self::Low(n) => Self::Low(n - dq),
            Self::High(n) => Self::High(n - dq),
            x => x,
        };
    }
    fn feed(&mut self, level: bool, cfg: u32, g: u64) -> bool {
        if cfg & 1 == 0 {
            *self = Self::Closed;
            return level;
        }
        if level ^ (cfg & (1 << 13) != 0) {
            if *self == Self::Closed {
                *self = Self::First(
                    u64::from(1 + (cfg >> 8 & 15)) * 8 * u64::from(1 + (cfg >> 1 & 15)) * g,
                );
            }
        } else {
            *self = Self::Closed
        }
        matches!(self, Self::First(_) | Self::High(_)) ^ (cfg & (1 << 12) != 0)
    }
}
pub(super) fn action(mode: u32, old: bool) -> bool {
    match mode {
        1 => false,
        2 => true,
        3 => !old,
        _ => old,
    }
}
#[derive(Default, Clone, PartialEq, Debug)]
pub(super) struct Operator {
    pub cmp: [u16; 2],
    pub full: [bool; 2],
    pub actions: [u32; 2],
    pub force: [u8; 2],
    pub delay: [u16; 2], // RED, FED
    pub gen: [bool; 2],
    pub nodes: [Delay; 2],
    pub carriers: [Carrier; 2],
    pub post: [bool; 2],
    pub sw: [bool; 2],
    pub live: [bool; 2],
    pub latched: [bool; 2],
    pub brakes: [[Option<bool>; 2]; 2],
}
impl Operator {
    pub fn elapse(&mut self, ticks: u64, dq: u64, carrier: u32, g: u64) {
        for d in &mut self.nodes {
            d.advance(ticks)
        }
        for c in &mut self.carriers {
            c.elapse(dq, carrier, g)
        }
    }
    pub fn pipe(&mut self, cfg: u32, carrier: u32, g: u64) {
        let bit = |n: u32| cfg & (1 << n) != 0;
        let [a, b] = self.gen;
        let fed_on = !bit(16);
        self.nodes[0].feed(
            if bit(11) { b } else { a },
            true,
            self.delay[0],
            !bit(15) || bit(8) && fed_on,
        );
        let r = self.nodes[0].level;
        self.nodes[1].feed(
            if bit(8) {
                r
            } else if bit(12) {
                b
            } else {
                a
            },
            false,
            self.delay[1],
            fed_on,
        );
        let p = if bit(15) { a } else { r ^ bit(13) };
        let s = if bit(16) {
            b
        } else {
            self.nodes[1].level ^ bit(14)
        };
        for (i, x) in [if bit(9) { s } else { p }, if bit(10) { p } else { s }]
            .into_iter()
            .enumerate()
        {
            self.post[i] = self.carriers[i].feed(x, carrier, g);
        }
    }
    pub fn output(&self, i: usize) -> bool {
        self.brakes[1][i]
            .or(self.brakes[0][i])
            .unwrap_or(self.post[i])
    }
    pub fn trip(&mut self, kind: usize, cfg: u32, down: bool) {
        self.latched[kind] = true;
        for i in 0..2 {
            let mode = cfg >> (8 + 8 * i + 4 * kind + 2 * usize::from(!down)) & 3;
            self.brakes[kind][i] = (mode != 0).then(|| action(mode, self.post[i]));
        }
    }
    pub fn release(&mut self, kind: usize) {
        self.latched[kind] = false;
        self.brakes[kind] = [None; 2];
    }
    pub fn generate(&mut self, events: u8, down: bool, nci: [u32; 2]) {
        for (i, one) in nci.into_iter().enumerate() {
            let held = u32::from(self.force[i]);
            if matches!(held, 1 | 2) {
                self.gen[i] = held == 2;
                continue;
            }
            if matches!(one, 1 | 2) {
                self.gen[i] = one == 2;
                continue;
            }
            let slots = if down {
                [0, 4, 5, 3, 2, 1]
            } else {
                [1, 4, 5, 3, 2, 0]
            };
            for j in slots {
                let mode = self.actions[i] >> (2 * (j + 6 * u32::from(down))) & 3;
                if events & (1 << j) != 0 && mode != 0 {
                    self.gen[i] = action(mode, self.gen[i]);
                    break;
                }
            }
        }
    }
}
