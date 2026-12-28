//! IWDG v1/v3 algorithms reused from project-owned legacy ip/iwdg.rs.
use super::wallclock::WallClock;
use crate::component::*;
#[cfg(test)]
#[path = "iwdg_tests.rs"]
mod tests;
#[derive(Clone, Debug)]
pub struct Iwdg {
    time: WallClock,
    synchronized: bool,
    pend_win: Option<(u32, f64)>,
    pend_ew: Option<(u32, f64)>,
    reset_request: Option<ResetCause>,
    lsi_request: bool,
    last_lost: bool,
    pub lsi_hz: f64,
    pub running: bool,
    pub unlocked: bool,
    pub pr: u32,
    pub rlr: u32,
    pub winr: u32,
    pub ewcr: u32,
    pub ewif: bool,
    /// firmware time (s) of the last reload
    pub reload_s: f64,
    /// EWI already raised for this reload
    ewi_done: bool,
    pub reloads: u64,
    /// IWDG v1 (STM32F4, module comment)
    pub v1: bool,
    /// counter value loaded at the last reload (v1: RLR at that time)
    pub cnt_rlr: u32,
    /// v1 updates in progress: (value, firmware time of the write)
    pub pend_pr: Option<(u32, f64)>,
    pub pend_rlr: Option<(u32, f64)>,
    /// firmware time of the start (0xCCCC) and the reload count then
    pub start_s: f64,
    pub start_reloads: u64,
}

/// IWDG v1: LSI cycles from a PR / RLR write (or the start, if later) to the end of the update
/// (board: 5.9 .. 6.8 cycles of the 34.3 kHz LSI; RM0090 21.4.4 "up to 5 RC 40 kHz cycles").
pub const V1_UPDATE_TICKS: f64 = 6.0;

impl Iwdg {
    pub fn synchronized(lsi_hz: f64) -> Self {
        Self {
            synchronized: true,
            ..Self::new(false, lsi_hz)
        }
    }
    pub fn new(v1: bool, lsi_hz: f64) -> Self {
        Self {
            time: WallClock::default(),
            synchronized: false,
            pend_win: None,
            pend_ew: None,
            reset_request: None,
            lsi_request: false,
            last_lost: false,
            lsi_hz,
            running: false,
            unlocked: false,
            pr: 0,
            rlr: 0xfff,
            winr: 0xfff,
            ewcr: 0,
            ewif: false,
            reload_s: 0.0,
            ewi_done: false,
            reloads: 0,
            v1,
            cnt_rlr: 0xfff,
            pend_pr: None,
            pend_rlr: None,
            start_s: 0.0,
            start_reloads: 0,
        }
    }
    pub fn set_time(&mut self, now: u64, seconds: f64, hz: u64) {
        self.time = WallClock {
            position: now,
            seconds,
            hz,
        };
    }
    pub(crate) fn take_lsi_request(&mut self) -> bool {
        std::mem::take(&mut self.lsi_request)
    }
    pub fn take_reset(&mut self) -> Option<ResetCause> {
        self.reset_request.take()
    }
    /// v1: firmware time at which an update written at `w` completes (None: not running yet).
    fn upd_done(&self, w: f64) -> Option<f64> {
        self.running.then(|| {
            w.max(self.start_s)
                + (if self.synchronized {
                    3.
                } else {
                    V1_UPDATE_TICKS
                }) / self.lsi_hz
        })
    }
    /// v1: complete the updates due by `t`.
    fn settle(&mut self, t: f64) {
        if let Some((v, w)) = self.pend_pr {
            if let Some(d) = self.upd_done(w).filter(|&d| d <= t) {
                // the counter goes on from its value at `d` at the new rate
                let c = self.counter(d);
                self.pr = v;
                self.cnt_rlr = c;
                self.reload_s = d;
                self.pend_pr = None;
            }
        }
        if let Some((v, w)) = self.pend_rlr {
            if let Some(d) = self.upd_done(w).filter(|&d| d <= t) {
                self.rlr = v;
                self.pend_rlr = None;
                // written before the start: the start's counter load happens with the new value
                // (board: PR 6 / RLR 0x123 written before 0xCCCC -> reset after 291 x 256 LSI
                // cycles, not 4095)
                if w <= self.start_s && self.reloads == self.start_reloads {
                    self.cnt_rlr = v;
                    self.reload_s = d;
                }
            }
        }
        if let Some((v, w)) = self.pend_win {
            if let Some(d) = self.upd_done(w).filter(|&d| d <= t) {
                self.winr = v;
                self.pend_win = None;
                self.reload(d);
            }
        }
        if let Some((v, w)) = self.pend_ew {
            if self.upd_done(w).is_some_and(|d| d <= t) {
                self.ewcr = v;
                self.pend_ew = None;
            }
        }
    }
    fn next_update(&self) -> Option<f64> {
        [
            self.pend_pr.map(|x| x.1),
            self.pend_rlr.map(|x| x.1),
            self.pend_win.map(|x| x.1),
            self.pend_ew.map(|x| x.1),
        ]
        .into_iter()
        .flatten()
        .filter_map(|w| self.upd_done(w))
        .reduce(f64::min)
    }
    fn tick_s(&self) -> f64 {
        let max = if self.v1 { 6 } else { 8 };
        let div = if self.pr >= max {
            (4u32 << max) as f64
        } else {
            (4u32 << self.pr) as f64
        };
        div / self.lsi_hz
    }
    /// Counter value at firmware time `t`.
    pub fn counter(&self, t: f64) -> u32 {
        let top = if self.v1 || self.synchronized {
            self.cnt_rlr
        } else {
            self.rlr
        };
        if !self.running {
            return top;
        }
        let n = ((t - self.reload_s) / self.tick_s()).floor().max(0.0) as u64;
        (top as u64).saturating_sub(n) as u32
    }
    /// Firmware time at which the counter reaches 0 (reset).
    pub fn expiry_s(&self) -> Option<f64> {
        let top = if self.v1 || self.synchronized {
            self.cnt_rlr
        } else {
            self.rlr
        };
        self.running
            .then(|| self.reload_s + top as f64 * self.tick_s())
    }
    /// Firmware time of the early wakeup interrupt (if enabled and not yet raised).
    pub fn ewi_s(&self) -> Option<f64> {
        let ewit = self.ewcr & 0xfff;
        let top = if self.synchronized {
            self.cnt_rlr
        } else {
            self.rlr
        };
        (self.running && self.ewcr & (1 << 15) != 0 && !self.ewi_done && ewit < top)
            .then(|| self.reload_s + (top - ewit) as f64 * self.tick_s())
    }
    pub fn irq_level(&self) -> bool {
        self.ewif && self.ewcr & (1 << 15) != 0
    }
    /// Bring the EWI flag up to date. Returns true when the counter expired (reset request).
    fn run_to(&mut self, t: f64) -> bool {
        if let Some(e) = self.ewi_s() {
            if t >= e {
                self.ewif = true;
                self.ewi_done = true;
            }
        }
        matches!(self.expiry_s(), Some(x) if t >= x)
    }
    fn reload(&mut self, t: f64) {
        self.reload_s = t;
        self.cnt_rlr = self.rlr;
        self.ewi_done = false;
        self.reloads += 1;
    }
    fn read_reg(&self, off: u32, t: f64) -> u32 {
        if self.synchronized && off == 0xc {
            return (self.running as u32) << 8
                | (self.ewif as u32) << 14
                | self.pend_pr.is_some() as u32
                | (self.pend_rlr.is_some() as u32) << 1
                | (self.pend_win.is_some() as u32) << 2
                | (self.pend_ew.is_some() as u32) << 3;
        }
        if self.v1 && off == 0x0c {
            return self.pend_pr.is_some() as u32 | (self.pend_rlr.is_some() as u32) << 1;
        }
        if self.v1 && off > 0x0c {
            return 0; // WINR / EWCR do not exist
        }
        match off {
            0x04 => self.pr,
            0x08 => self.rlr,
            0x0c => (self.ewif as u32) << 14,
            0x10 => self.winr,
            0x14 => self.ewcr & !(1 << 14),
            _ => {
                let _ = t;
                0
            }
        }
    }
    /// Register write. Ok(None) = fine, Ok(Some(msg)) = write lost (locked), Err(msg) = reset
    /// (window violation).
    fn write_reg(&mut self, off: u32, v: u32, t: f64) -> Result<Option<String>, String> {
        if off == 0x00 {
            match v & 0xffff {
                0xcccc => {
                    if !self.running {
                        self.running = true;
                        self.lsi_request = self.synchronized;
                        self.start_s = t;
                        self.reload(t);
                        self.start_reloads = self.reloads;
                    }
                }
                0xaaaa => {
                    if self.v1 || self.synchronized {
                        self.unlocked = false;
                    }
                    if self.running {
                        let c = self.counter(t);
                        if self.winr < self.rlr && c > self.winr {
                            return Err(format!(
                                "IWDG refreshed outside the window (counter {c} > WINR {})",
                                self.winr
                            ));
                        }
                    }
                    self.reload(t);
                }
                0x5555 => self.unlocked = true,
                _ => self.unlocked = false,
            }
            return Ok(None);
        }
        if self.synchronized && off == 0x14 && v & 0x4000 != 0 {
            self.ewif = false;
            if !self.unlocked || v & 0x8fff == self.ewcr {
                return Ok(None);
            }
        }
        if !self.unlocked {
            return Ok(Some(format!("IWDG+0x{off:02x} <- 0x{v:08x} lost: registers write-protected (write 0x5555 to IWDG_KR first)")));
        }
        if self.v1 && off >= 0x0c {
            return Ok(None);
        }
        if self.synchronized && matches!(off, 0x10 | 0x14) {
            let (pending, mask) = if off == 0x10 {
                (&mut self.pend_win, 0xfff)
            } else {
                (&mut self.pend_ew, 0x8fff)
            };
            if pending.is_some() {
                return Ok(Some("IWDG update pending".into()));
            }
            *pending = Some((v & mask, t));
            return Ok(None);
        }
        if (self.v1 || self.synchronized) && matches!(off, 0x04 | 0x08) {
            let (pend, name, v) = if off == 0x04 {
                (&mut self.pend_pr, "PR", v & if self.v1 { 7 } else { 15 })
            } else {
                (&mut self.pend_rlr, "RLR", v & 0xfff)
            };
            if pend.is_some() {
                let bit = if off == 0x04 { "PVU" } else { "RVU" };
                return Ok(Some(format!("IWDG_{name} <- 0x{v:x} lost: previous update still in progress (SR.{bit} = 1; poll it before writing)")));
            }
            *pend = Some((v, t));
            return Ok(None);
        }
        match off {
            0x04 => self.pr = v & if self.v1 { 7 } else { 0xf },
            0x08 => self.rlr = v & 0xfff,
            0x10 => {
                // writing WINR also reloads the counter (RM0456; HAL_IWDG_Init relies on it)
                self.winr = v & 0xfff;
                if self.running {
                    self.reload(t);
                }
            }
            0x14 => {
                if v & (1 << 14) != 0 {
                    self.ewif = false;
                }
                self.ewcr = v & 0x8fff;
            }
            _ => {}
        }
        Ok(None)
    }
}

impl MmioDevice for Iwdg {
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        super::access::check(o, a, 0x400)?;
        Ok(super::access::extract(
            self.read_reg(o & !3, self.time.at(a.position)),
            o,
            a.width,
        ))
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        super::access::check(o, a, 0x400)?;
        self.settle(self.time.at(a.position));
        self.peek(o, a)
    }
    fn write(&mut self, o: u32, v: u32, a: Access) -> Result<Effects, AccessError> {
        super::access::check(o, a, 0x400)?;
        let t = self.time.at(a.position);
        self.settle(t);
        self.last_lost = false;
        match self.write_reg(o & !3, super::access::payload(v, o, a.width), t) {
            Ok(Some(_)) => self.last_lost = true,
            Err(_) => self.reset_request = Some(ResetCause::IndependentWatchdog),
            _ => {}
        }
        Ok(Effects::default())
    }
    fn access_limitation(&self, _: u32, v: Option<u32>, _: Access) -> Option<AccessLimitation> {
        (v.is_some() && self.last_lost).then_some(AccessLimitation::WriteProtected)
    }
}
impl Timed for Iwdg {
    fn next_deadline(&self) -> Option<u64> {
        if self.reset_request.is_some() {
            return None;
        }
        [self.expiry_s(), self.ewi_s(), self.next_update()]
            .into_iter()
            .flatten()
            .filter_map(|t| self.time.deadline(t))
            .min()
    }
    fn on_deadline(&mut self) -> Effects {
        if let Some(p) = self.next_deadline() {
            let t = self.time.at(p);
            self.settle(t);
            if self.run_to(t) {
                self.reset_request = Some(ResetCause::IndependentWatchdog);
            }
            self.time = WallClock {
                position: p,
                seconds: t,
                hz: self.time.hz,
            };
        }
        Effects::default()
    }
}
impl IrqSource for Iwdg {
    fn irq_level(&self) -> bool {
        !self.v1 && Iwdg::irq_level(self)
    }
}
impl Resettable for Iwdg {
    fn reset(&mut self, _: u64) {
        let time = self.time;
        *self = Self {
            synchronized: self.synchronized,
            ..Self::new(self.v1, self.lsi_hz)
        };
        self.time = time;
    }
}
