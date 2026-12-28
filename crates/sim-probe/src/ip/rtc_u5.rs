//! RTC3 has a separate status/clear pair and one combined nonsecure IRQ.
//! Its APB gate is independent of the backup clock that drives the calendar.
use super::*;
use crate::ip::access;

#[derive(Clone, Debug)]
pub struct RtcU5 {
    calendar: Rtc,
    independent_alarm_wakeup: bool,
    // Last asynchronous prescaler tick tested by the two comparators.
    alarm_tick: u64,
    underflow: bool,
    initialized: bool,
    security: [u32; 2],
    binary_alarm: [u32; 2],
}
impl Default for RtcU5 {
    fn default() -> Self {
        Self {
            independent_alarm_wakeup: false,
            calendar: Rtc {
                dbp: false,
                rtc3_mode: Some(0),
                ..Rtc::new()
            },
            alarm_tick: 0,
            underflow: false,
            initialized: false,
            security: [0; 2],
            binary_alarm: [0; 2],
        }
    }
}
impl RtcU5 {
    pub(crate) fn with_independent_alarm_wakeup() -> Self {
        Self {
            independent_alarm_wakeup: true,
            ..Self::default()
        }
    }
    fn mode(&self) -> u32 {
        self.calendar.rtc3_mode.unwrap_or(0)
    }
    fn ticks(&self, c: f64) -> u64 {
        self.calendar.run_from.map_or(0, |start| {
            ((c - start).max(0.0) / self.calendar.div_a()).floor() as u64
        })
    }
    // Next tick at which the selected low SSR bits can match. For BCD,
    // SSR wraps at PREDIV_S, which need not be a power of two.
    fn candidate(&self, i: usize, after: u64) -> Option<u64> {
        let r = &self.calendar;
        let ssreg = [r.alrmassr, r.alrmbssr][i];
        let binary = self.mode() & 0x300 != 0;
        let period = if binary {
            1u64 << 32
        } else {
            u64::from(r.pred_s()) + 1
        };
        let ss = (u64::from(r.cal_ss) + period - after % period) % period;
        let bits = (ssreg >> 24) & 0x3f;
        if bits == 0 {
            return after.checked_add(if binary && self.mode() & 0x300 == 0x200 {
                ss % (1 << (8 + ((self.mode() >> 10) & 7))) + 1
            } else {
                ss + 1
            });
        }
        let mask = (1u64 << bits.min(32)) - 1;
        let target = u64::from(if binary {
            self.binary_alarm[i]
        } else {
            ssreg & 0x7fff
        }) & mask;
        if target >= period {
            return None;
        }
        let delta = (ss.wrapping_sub(target + 1) & mask) + 1;
        after.checked_add(if delta <= ss {
            delta
        } else {
            ss + 1 + ((period - 1 - target) & mask)
        })
    }
    fn sync(&mut self, t: f64) {
        let r = &mut self.calendar;
        let c = r.sync(t);
        let tick = self.ticks(c);
        let from = self.alarm_tick;
        self.alarm_tick = tick;
        if tick <= from {
            return;
        }
        let mode = self.mode() & 0x300;
        if mode != 0 && (tick >> 32) != (from >> 32) {
            self.underflow = true;
        }
        for i in 0..2 {
            let en = ALRAE << i;
            let flag = ALRAF << i;
            if self.calendar.cr & en == 0 || self.calendar.flags & flag != 0 {
                continue;
            }
            let mut cursor = from;
            while let Some(next) = self.candidate(i, cursor).filter(|&n| n <= tick) {
                let r = &self.calendar;
                let at = r.run_from.unwrap() + next as f64 * r.div_a();
                let (ss, tr, dr) = r.calendar(at);
                if mode == 0x100 || alarm_match([r.alrmar, r.alrmbr][i], tr, dr) {
                    self.calendar.flags |= flag;
                    break;
                }
                // The calendar fields cannot change before this second ends.
                cursor = next.saturating_add(u64::from(if mode == 0x200 {
                    ss & ((1 << (8 + ((self.mode() >> 10) & 7))) - 1)
                } else {
                    ss
                }));
            }
        }
    }
    pub fn set_time(&mut self, p: u64, s: f64, hz: u64) {
        self.calendar.set_time(p, s, hz);
    }
    pub fn set_supply(&mut self, on: bool) {
        self.calendar.set_supply(on);
    }
    pub fn set_clock(&mut self, on: bool, hz: f64, t: f64) {
        self.sync(t);
        self.calendar.set_clock(on, hz, t);
    }
    pub fn system_reset(&mut self, p: u64) {
        self.sync(self.calendar.time.at(p));
        if self.calendar.init {
            self.alarm_tick = 0;
        }
        self.calendar.system_reset(p);
        self.calendar.wpr = 0;
    }
    pub fn irq_level(&self) -> bool {
        self.masked() != 0
    }
    fn status(&self) -> u32 {
        (self.calendar.flags >> 8 & 7) | (u32::from(self.underflow) << 6)
    }
    fn masked(&self) -> u32 {
        self.status() & ((self.calendar.cr >> 12 & 7) | ((self.calendar.cr >> 1) & 64))
    }
    fn legacy_offset(o: u32) -> Option<u32> {
        Some(match o {
            0 | 4 | 0x10 | 0x14 | 0x24 | 0x2c | 0x30 | 0x34 | 0x38 => o,
            8 => 0x28,
            0x18 => 8,
            0x28 => 0x3c,
            0x40 => 0x1c,
            0x44 => 0x44,
            0x48 => 0x20,
            0x4c => 0x48,
            _ => return None,
        })
    }
    fn reg(&mut self, o: u32, t: f64, live: bool) -> u32 {
        self.sync(t);
        if let Some(off) = Self::legacy_offset(o) {
            return self.calendar.read_reg(off, t, live);
        }
        let c = self.calendar.sync(t);
        match o {
            0xc => {
                (self.calendar.isr(c) & 0xe4) | 3 | self.mode() | (u32::from(self.initialized) << 4)
            }
            0x1c | 0x20 => self.security[((o - 0x1c) / 4) as usize],
            0x50 => self.status(),
            0x54 => self.masked(),
            0x70 | 0x74 => self.binary_alarm[((o - 0x70) / 4) as usize],
            _ => 0,
        }
    }
}
impl MmioDevice for RtcU5 {
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        access::check(o, a, 0x400)?;
        let t = self.calendar.time.at(a.position);
        Ok(access::extract(
            self.clone().reg(o & !3, t, false),
            o,
            a.width,
        ))
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        access::check(o, a, 0x400)?;
        let t = self.calendar.time.at(a.position);
        Ok(access::extract(self.reg(o & !3, t, true), o, a.width))
    }
    fn write(&mut self, o: u32, v: u32, a: Access) -> Result<Effects, AccessError> {
        access::check(o, a, 0x400)?;
        let t = self.calendar.time.at(a.position);
        self.sync(t);
        let r = &mut self.calendar;
        r.limitation = None;
        let c = r.sync(t);
        let v = access::payload(v, o, a.width);
        if !r.dbp {
            r.limitation = Some(AccessLimitation::WriteProtected);
            return Ok(Effects::default());
        }
        match o & !3 {
            0x5c => {
                r.flags &= !((v & 7) << 8);
                if v & 64 != 0 {
                    self.underflow = false;
                }
            }
            0xc => {
                if r.wpr == 2 {
                    if r.in_init() {
                        r.rtc3_mode = Some(v & 0x1f00);
                        if v & INIT == 0 {
                            self.initialized = true;
                            self.alarm_tick = 0;
                        }
                    }
                    r.write_reg(0xc, v | ISR_FLAGS, t);
                } else if v & RSF == 0 && r.cr & BYPSHAD == 0 {
                    r.rsf = false;
                    r.shadow_frozen = Some(r.shadow(c));
                    r.rsf_at = (!r.init).then_some(c + SYNC_CYC);
                }
            }
            0x1c | 0x20 if r.wpr == 2 => self.security[((o - 0x1c) / 4) as usize] = v,
            // Rev X: DBP still applies. WPR protects calendar configuration,
            // not these six control bits. Keep WUCKSEL and the rest unchanged.
            0x18 if self.independent_alarm_wakeup && r.wpr != 2 => {
                let mask = ALRAE | ALRBE | WUTE | ALRAIE | ALRBIE | WUTIE;
                let lane = access::payload(u32::MAX, o, a.width);
                if (r.cr ^ v) & lane & !mask != 0 {
                    r.limitation = Some(AccessLimitation::WriteProtected);
                }
                r.write_cr((r.cr & !(mask & lane)) | (v & mask), c, t);
            }
            0x14 if self.independent_alarm_wakeup => {
                if r.cr & WUTE == 0 && r.wutwf.val {
                    r.wutr = v & 0xffff;
                } else {
                    r.limitation = Some(AccessLimitation::WriteProtected);
                }
            }
            // RTC3 permits writes to each alarm as soon as its enable is clear.
            0x40 | 0x44 | 0x48 | 0x4c | 0x70 | 0x74 => {
                let reg = o & !3;
                let b = matches!(reg, 0x48 | 0x4c | 0x74);
                let independent = self.independent_alarm_wakeup;
                if (!independent && r.wpr != 2) || r.cr & (ALRAE << u32::from(b)) != 0 {
                    r.limitation = Some(AccessLimitation::WriteProtected);
                } else {
                    let mask = if r.rtc3_mode.is_some_and(|m| m & 0x300 != 0) {
                        0x3f00_7fff
                    } else {
                        0x0f00_7fff
                    };
                    match reg {
                        0x40 => r.alrmar = v,
                        0x48 => r.alrmbr = v,
                        _ => {
                            // H5 exposes the low comparator bits in both views.
                            // Writing ALRxBINR must not clear the MASKSS field.
                            let ss = if b { &mut r.alrmbssr } else { &mut r.alrmassr };
                            let binary = &mut self.binary_alarm[usize::from(b)];
                            if reg < 0x70 {
                                *ss = v & mask;
                                if independent {
                                    *binary = (*binary & !0x7fff) | (v & 0x7fff);
                                }
                            } else {
                                *binary = v;
                                if independent {
                                    *ss = (*ss & !0x7fff) | (v & 0x7fff);
                                }
                            }
                        }
                    }
                }
            }
            off => {
                if let Some(off) = Self::legacy_offset(off) {
                    r.write_reg(off, v, t);
                }
            }
        }
        Ok(Effects::default())
    }
    fn access_limitation(&self, _: u32, _: Option<u32>, _: Access) -> Option<AccessLimitation> {
        self.calendar.limitation
    }
}
impl Timed for RtcU5 {
    fn next_deadline(&self) -> Option<u64> {
        let r = &self.calendar;
        let mut due = r.next_deadline();
        if let Some(start) = r.run_from.filter(|_| r.clk_on) {
            let mut consider = |n: u64| {
                if let Some(p) = r.time.deadline(r.time_of(start + n as f64 * r.div_a())) {
                    due = Some(due.map_or(p, |d| d.min(p)));
                }
            };
            for i in 0..2 {
                if r.cr & (ALRAE << i) != 0 && r.flags & (ALRAF << i) == 0 {
                    if let Some(n) = self.candidate(i, self.alarm_tick) {
                        consider(n);
                    }
                }
            }
            if self.mode() & 0x300 != 0 && !self.underflow {
                consider(((self.alarm_tick >> 32) + 1) << 32);
            }
        }
        due
    }
    fn on_deadline(&mut self) -> Effects {
        if let Some(p) = self.next_deadline() {
            let t = self.calendar.time.at(p);
            self.sync(t);
            self.set_time(p, t, self.calendar.time.hz);
        }
        Effects::default()
    }
}
impl Resettable for RtcU5 {
    fn reset(&mut self, p: u64) {
        self.calendar.reset(p);
        self.calendar.rtc3_mode = Some(0);
        self.calendar.dbp = false;
        self.alarm_tick = 0;
        self.underflow = false;
        self.initialized = false;
        self.binary_alarm = [0; 2];
        self.security = [0; 2];
    }
}

#[cfg(test)]
#[path = "rtc_u5_tests.rs"]
mod tests;
