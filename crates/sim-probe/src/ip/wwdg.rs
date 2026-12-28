//! STM32 window watchdog, clocked by the APB prescaler.
use crate::component::*;
#[cfg(test)]
#[path = "wwdg_tests.rs"]
mod tests;
#[derive(Clone, Debug)]
pub struct Wwdg {
    v1: bool,
    active: bool,
    t_load: u32,
    load_at: u64,
    phase: u64,
    cfr: u32,
    ewif: bool,
    ewi_done: bool,
    pclk_div: u64,
    clk_on: bool,
    reset_request: Option<ResetCause>,
}
impl Default for Wwdg {
    fn default() -> Self {
        Self::new()
    }
}
impl Wwdg {
    pub fn new() -> Self {
        Self::with_version(false)
    }
    pub fn with_version(v1: bool) -> Self {
        Self {
            v1,
            active: false,
            t_load: 127,
            load_at: 0,
            phase: 0,
            cfr: 127,
            ewif: false,
            ewi_done: false,
            pclk_div: 1,
            clk_on: false,
            reset_request: None,
        }
    }
    fn tick(&self) -> u64 {
        let wdgtb = if self.v1 {
            (self.cfr >> 7) & 3
        } else {
            (self.cfr >> 11) & 7
        };
        self.pclk_div.max(1) * 4096 * (1 << wdgtb)
    }
    fn counter(&self, now: u64) -> u32 {
        if !self.active || !self.clk_on {
            self.t_load
        } else {
            u64::from(self.t_load).saturating_sub(
                now.saturating_sub(self.load_at).saturating_add(self.phase) / self.tick(),
            ) as u32
        }
    }
    fn time_of(&self, v: u32) -> Option<u64> {
        if self.active && self.clk_on && self.t_load > v {
            self.load_at
                .checked_add(u64::from(self.t_load - v) * self.tick() - self.phase)
        } else {
            None
        }
    }
    pub fn take_reset(&mut self) -> Option<ResetCause> {
        self.reset_request.take()
    }
    pub fn set_clock(&mut self, on: bool, div: u64, now: u64) {
        if self.active && (div != self.pclk_div || on != self.clk_on) {
            self.t_load = self.counter(now);
            let elapsed = if self.clk_on {
                now.saturating_sub(self.load_at)
            } else {
                0
            };
            let phase = self.phase.saturating_add(elapsed) % self.tick();
            self.phase = phase * div.max(1) / self.pclk_div.max(1);
            self.load_at = now;
        }
        self.pclk_div = div;
        self.clk_on = on;
    }
}
impl MmioDevice for Wwdg {
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        super::access::check(o, a, 0x400)?;
        let v = match o & !3 {
            0 => self.counter(a.position) | ((self.active as u32) << 7),
            4 => self.cfr,
            8 => self.ewif as u32,
            _ => 0,
        };
        Ok(super::access::extract(v, o, a.width))
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        self.peek(o, a)
    }
    fn write(&mut self, o: u32, v: u32, a: Access) -> Result<Effects, AccessError> {
        super::access::check(o, a, 0x400)?;
        if !self.clk_on {
            return Ok(Effects::default());
        }
        let v = super::access::payload(v, o, a.width);
        match o & !3 {
            0 => {
                let t = v & 127;
                if self.active || v & 128 != 0 {
                    if (self.active && self.counter(a.position) > (self.cfr & 127)) || t & 64 == 0 {
                        self.reset_request = Some(ResetCause::WindowWatchdog);
                        return Ok(Effects::default());
                    }
                    self.active = true;
                }
                self.t_load = t;
                self.phase = 0;
                self.load_at = a.position;
                self.ewi_done = t <= 64;
            }
            4 => {
                let old_tick = self.tick();
                let value = self.counter(a.position);
                self.cfr = if self.v1 {
                    v & 0x3ff
                } else {
                    (v & 0x3a7f) | (self.cfr & 512)
                };
                if self.active && self.tick() != old_tick {
                    self.t_load = value;
                    self.phase = 0;
                    self.load_at = a.position;
                }
            }
            8 if v & 1 == 0 => self.ewif = false,
            _ => {}
        }
        Ok(Effects::default())
    }
}
impl Timed for Wwdg {
    fn next_deadline(&self) -> Option<u64> {
        if self.reset_request.is_some() {
            return None;
        }
        [
            if self.ewi_done {
                None
            } else {
                self.time_of(64)
            },
            self.time_of(63),
        ]
        .into_iter()
        .flatten()
        .min()
    }
    fn on_deadline(&mut self) -> Effects {
        if let Some(t) = self.next_deadline() {
            if !self.ewi_done && self.time_of(64).is_some_and(|d| d <= t) {
                self.ewif = true;
                self.ewi_done = true;
            }
            if self.time_of(63).is_some_and(|d| d <= t) {
                self.reset_request = Some(ResetCause::WindowWatchdog);
            }
        }
        Effects::default()
    }
}
impl IrqSource for Wwdg {
    fn irq_level(&self) -> bool {
        self.ewif && self.cfr & 512 != 0
    }
}
impl Resettable for Wwdg {
    fn reset(&mut self, _: u64) {
        let on = self.clk_on;
        let div = self.pclk_div;
        *self = Self::with_version(self.v1);
        self.clk_on = on;
        self.pclk_div = div;
    }
}
