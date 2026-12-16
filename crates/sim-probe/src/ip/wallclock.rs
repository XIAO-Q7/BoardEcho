//! A local mapping from logical positions to the shared physical-time epoch.
#[derive(Clone, Copy, Debug)]
pub struct WallClock {
    pub position: u64,
    pub seconds: f64,
    pub hz: u64,
}
impl Default for WallClock {
    fn default() -> Self {
        Self {
            position: 0,
            seconds: 0.0,
            hz: 16_000_000,
        }
    }
}
impl WallClock {
    pub fn at(&self, p: u64) -> f64 {
        self.seconds + p.saturating_sub(self.position) as f64 / self.hz.max(1) as f64
    }
    pub fn deadline(&self, t: f64) -> Option<u64> {
        // Preserve the legacy scheduler's ceil conversion, including its possible
        // one-position floating-point rounding. Direct advance(t) is not an oracle
        // for the deadline actually chosen by the old scheduler while sleeping.
        self.position
            .checked_add(((t - self.seconds) * self.hz.max(1) as f64).ceil().max(1.0) as u64)
    }
}
