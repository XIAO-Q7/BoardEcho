//! Index both BCK polarities on one rational MCLK lattice. This also lets a
//! disconnected MCLK run for arbitrarily long spans without scheduling edges.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Divider {
    n: u32,
    b: u32,
    a: u32,
    pub source: u64,
}
impl Divider {
    pub fn decode(clk: u32, frac: u32, pll: u64) -> Result<Self, &'static str> {
        let raw = clk & 255;
        let n = match raw {
            0 => 256,
            1 => 2,
            n => n,
        };
        let z = frac & 511;
        let y = frac >> 9 & 511;
        let x = frac >> 18 & 511;
        let neg = frac >> 27 != 0;
        let (a, b) = if z == 0 {
            if x != 0 || y > 1 || neg {
                return Err("invalid integral I2S divider");
            }
            (1, 0)
        } else {
            let a = (x + 1) * z + y;
            let b = if neg { a - z } else { z };
            if y >= z || b == 0 || b >= a || (neg && z * 2 >= a) || (!neg && z * 2 > a) {
                return Err("invalid fractional I2S divider");
            }
            (a, b)
        };
        let source = match clk >> 27 & 3 {
            0 => 12,
            1 => pll,
            2 => 3,
            _ if raw == 1 => return Err("unqualified external I2S clock bypass"),
            _ => 0,
        };
        Ok(Self { n, b, a, source })
    }
    /// A source epoch changes the duration of a source cycle, not the number
    /// already counted by the CLKM and BCK counters.
    pub fn rebase(self, next: Self, t: u64) -> Option<u64> {
        if (self.n, self.b, self.a) != (next.n, next.b, next.a) {
            return None;
        }
        let h = self.half(t);
        let (old, new) = (self.offset(h), next.offset(h));
        (new + (u128::from(t) - old) * (next.offset(h + 1) - new) / (self.offset(h + 1) - old))
            .try_into()
            .ok()
    }
    pub fn valid(self) -> bool {
        (2..=256).contains(&self.n)
            && self.a <= 512 * 511 + 510
            && self.b < self.a
            && matches!(self.source, 0 | 2 | 3 | 12)
    }
    pub fn minimum_slave_period(self) -> u128 {
        u128::from(if self.source == 0 { 2 } else { self.source }) * u128::from(self.n) * 8
    }
    fn cycles(self, j: u128) -> u128 {
        j * u128::from(self.n) + j * u128::from(self.b) / u128::from(self.a)
    }
    pub fn offset(self, h: u64) -> u128 {
        let j = u128::from(h / 2);
        // In external mode the unit of time here is an observed source half edge.
        let s = u128::from(if self.source == 0 { 2 } else { self.source });
        let t = self.cycles(j) * s;
        if h & 1 == 0 {
            t
        } else {
            (t + self.cycles(j + 1) * s) / 2
        }
    }
    pub fn half(self, t: u64) -> u64 {
        // Estimate with the unquantized ratio; at most one period of correction.
        let s = if self.source == 0 { 2 } else { self.source };
        let j = u128::from(t) * u128::from(self.a)
            / (u128::from(s) * (u128::from(self.n) * u128::from(self.a) + u128::from(self.b)));
        let mut h = (j as u64) * 2;
        while self.offset(h + 1) <= u128::from(t) {
            h += 1;
        }
        h
    }
}
