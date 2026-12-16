//! Shared backup-domain calendar and F4 register interface. The F4 timing
//! approximations from legacy ip/rtc_f4.rs are retained.
use super::wallclock::WallClock;
use crate::component::*;
#[cfg(test)]
#[path = "rtc_tests.rs"]
mod tests;
const SYNC_CYC: f64 = 2.0;
/// RTCCLK cycles from INIT = 0 until the calendar counts again (RM0090 26.3.5 step 5).
const RESTART_CYC: f64 = 4.0;

const TR_MASK: u32 = 0x007f_7f7f;
const DR_MASK: u32 = 0x00ff_ff3f;
const DR_RESET: u32 = 0x0000_2101;
const PRER_RESET: u32 = 0x007f_00ff;
const PRER_MASK: u32 = 0x007f_7fff;
const TAFCR_MASK: u32 = 0x0007_ff9f;

// RTC_ISR
const ALRAWF: u32 = 1 << 0;
const ALRBWF: u32 = 1 << 1;
const WUTWF: u32 = 1 << 2;
const INITS: u32 = 1 << 4;
const RSF: u32 = 1 << 5;
const INITF: u32 = 1 << 6;
const INIT: u32 = 1 << 7;
const ALRAF: u32 = 1 << 8;
const ALRBF: u32 = 1 << 9;
const WUTF: u32 = 1 << 10;
const TSF: u32 = 1 << 11;
const TAMP1F: u32 = 1 << 13;
const TAMP2F: u32 = 1 << 14;
/// rc_w0 event flags ALRAF..TAMP2F
const ISR_FLAGS: u32 = 0x7f00;
/// ISR bits writable while the registers are write protected (RM0090 26.3.5: ISR[13:8])
const ISR_UNPROTECTED: u32 = 0x3f00;

// RTC_CR
const FMT: u32 = 1 << 6;
const BYPSHAD: u32 = 1 << 5;
const ALRAE: u32 = 1 << 8;
const ALRBE: u32 = 1 << 9;
const WUTE: u32 = 1 << 10;
const ALRAIE: u32 = 1 << 12;
const ALRBIE: u32 = 1 << 13;
const WUTIE: u32 = 1 << 14;
const TSIE: u32 = 1 << 15;
/// CR bits writable in initialization mode only: DCE, FMT, REFCKON (26.6.3 note)
const CR_INIT_ONLY: u32 = (1 << 7) | FMT | (1 << 4);

fn bcd(v: u32) -> u32 {
    (v >> 4) * 10 + (v & 0xf)
}
fn to_bcd(v: u32) -> u32 {
    ((v / 10) << 4) | (v % 10)
}

/// Calendar in binary, hours 0..23.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Cal {
    y: u32,
    mo: u32,
    d: u32,
    wd: u32,
    h: u32,
    mi: u32,
    s: u32,
}

impl Cal {
    fn from_regs(tr: u32, dr: u32, fmt12: bool) -> Cal {
        let hr = bcd((tr >> 16) & 0x3f);
        let h = if fmt12 {
            hr % 12 + if tr & (1 << 22) != 0 { 12 } else { 0 }
        } else {
            hr
        };
        Cal {
            y: bcd((dr >> 16) & 0xff),
            mo: bcd((dr >> 8) & 0x1f),
            d: bcd(dr & 0x3f),
            wd: (dr >> 13) & 7,
            h,
            mi: bcd((tr >> 8) & 0x7f),
            s: bcd(tr & 0x7f),
        }
    }
    fn to_regs(self, fmt12: bool) -> (u32, u32) {
        let (hr, pm) = if fmt12 {
            (
                if self.h.is_multiple_of(12) {
                    12
                } else {
                    self.h % 12
                },
                self.h >= 12,
            )
        } else {
            (self.h, false)
        };
        let tr = ((pm as u32) << 22) | (to_bcd(hr) << 16) | (to_bcd(self.mi) << 8) | to_bcd(self.s);
        let dr = (to_bcd(self.y) << 16) | (self.wd << 13) | (to_bcd(self.mo) << 8) | to_bcd(self.d);
        (tr, dr)
    }
    fn days_in_month(&self) -> u32 {
        match self.mo {
            2 => {
                if self.y.is_multiple_of(4) {
                    29
                } else {
                    28
                }
            }
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        }
    }
    fn next_day(&mut self) {
        self.wd = if self.wd >= 7 { 1 } else { self.wd + 1 };
        if self.d >= self.days_in_month() {
            self.d = 1;
            if self.mo >= 12 {
                self.mo = 1;
                self.y = (self.y + 1) % 100;
            } else {
                self.mo += 1;
            }
        } else {
            self.d += 1;
        }
    }
    fn add_secs(&mut self, n: u64) {
        let tod = self.h as u64 * 3600 + self.mi as u64 * 60 + self.s as u64 + n;
        let (days, tod) = (tod / 86_400, tod % 86_400);
        self.h = (tod / 3600) as u32;
        self.mi = (tod / 60 % 60) as u32;
        self.s = (tod % 60) as u32;
        for _ in 0..days {
            self.next_day();
        }
    }
}

/// Alarm register (ALRMAR / ALRMBR layout) against the calendar TR / DR.
fn alarm_match(a: u32, tr: u32, dr: u32) -> bool {
    let sec = a & (1 << 7) != 0 || a & 0x7f == tr & 0x7f;
    let min = a & (1 << 15) != 0 || (a >> 8) & 0x7f == (tr >> 8) & 0x7f;
    let hour = a & (1 << 23) != 0 || (a >> 16) & 0x7f == (tr >> 16) & 0x7f;
    let day = a & (1 << 31) != 0
        || if a & (1 << 30) != 0 {
            (a >> 24) & 0xf == (dr >> 13) & 7
        } else {
            (a >> 24) & 0x3f == dr & 0x3f
        };
    sec && min && hour && day
}

/// A status bit following a control bit through the RTCCLK synchroniser.
#[derive(Clone, Copy, Debug, Default)]
struct Synced {
    val: bool,
    /// (target value, RTCCLK cycle count at which it is reached)
    pend: Option<(bool, f64)>,
}

impl Synced {
    fn new(val: bool) -> Self {
        Synced { val, pend: None }
    }
    fn target(&mut self, want: bool, c: f64) {
        match self.pend {
            Some((w, _)) if w == want => {}
            _ if self.val == want => self.pend = None,
            _ => self.pend = Some((want, c + SYNC_CYC)),
        }
    }
    fn update(&mut self, c: f64) {
        if let Some((w, at)) = self.pend {
            if c >= at {
                self.val = w;
                self.pend = None;
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct Rtc {
    time: WallClock,
    // RTC3 counter mode (None for the F4 register interface).
    rtc3_mode: Option<u32>,
    limitation: Option<AccessLimitation>,
    // RTCCLK: cycle count c(t) = c_anchor + (t - t_anchor) * hz while on
    clk_on: bool,
    clk_hz: f64,
    c_anchor: f64,
    t_anchor: f64,
    /// PWR_CR.DBP (backup-domain write access)
    dbp: bool,
    /// write protection: 0 locked, 1 got 0xCA, 2 unlocked
    wpr: u8,
    cr: u32,
    prer: u32,
    wutr: u32,
    calibr: u32,
    alrmar: u32,
    alrmbr: u32,
    alrmassr: u32,
    alrmbssr: u32,
    calr: u32,
    tafcr: u32,
    bkp: [u32; 20],
    // ISR
    init: bool,
    initf: Synced,
    rsf: bool,
    rsf_at: Option<f64>,
    flags: u32,
    alrawf: Synced,
    alrbwf: Synced,
    wutwf: Synced,
    // calendar: TR / DR / SS at `run_from` (cycle count where counting (re)starts); None =
    // stopped (init mode)
    cal_tr: u32,
    cal_dr: u32,
    cal_ss: u32,
    run_from: Option<f64>,
    // shadow registers: frozen (SS, TR, DR) while BYPSHAD=0 and RSF=0
    shadow_frozen: Option<(u32, u32, u32)>,
    lock_tr: Option<u32>,
    lock_dr: Option<u32>,
    // alarms: whole seconds since `run_from` already compared, with the calendar there
    alarm_secs: u64,
    alarm_cal: Option<(u64, Cal)>,
    // wakeup timer: cycle count of the next WUTF
    wut_next: Option<f64>,
}

impl Rtc {
    pub fn new() -> Self {
        Self {
            time: WallClock::default(),
            rtc3_mode: None,
            limitation: None,
            clk_on: false,
            clk_hz: 0.0,
            c_anchor: 0.0,
            t_anchor: 0.0,
            dbp: true,
            wpr: 0,
            cr: 0,
            prer: PRER_RESET,
            wutr: 0xffff,
            calibr: 0,
            alrmar: 0,
            alrmbr: 0,
            alrmassr: 0,
            alrmbssr: 0,
            calr: 0,
            tafcr: 0,
            bkp: [0; 20],
            // ISR backup-domain reset value 0x0000_0007: ALRAWF, ALRBWF, WUTWF
            init: false,
            initf: Synced::new(false),
            rsf: false,
            rsf_at: Some(SYNC_CYC),
            flags: 0,
            alrawf: Synced::new(true),
            alrbwf: Synced::new(true),
            wutwf: Synced::new(true),
            cal_tr: 0,
            cal_dr: DR_RESET,
            cal_ss: PRER_RESET & 0x7fff,
            run_from: Some(0.0),
            shadow_frozen: Some((0, 0, DR_RESET)),
            lock_tr: None,
            lock_dr: None,
            alarm_secs: 0,
            alarm_cal: None,
            wut_next: None,
        }
    }

    fn fmt12(&self) -> bool {
        self.cr & FMT != 0
    }
    fn div_a(&self) -> f64 {
        (((self.prer >> 16) & 0x7f) + 1) as f64
    }
    fn pred_s(&self) -> u32 {
        self.prer & 0x7fff
    }
    /// RTCCLK cycles counted up to firmware time `t`.
    fn cycles(&self, t: f64) -> f64 {
        self.c_anchor
            + if self.clk_on {
                (t - self.t_anchor).max(0.0) * self.clk_hz
            } else {
                0.0
            }
    }
    /// Firmware time at which the cycle count reaches `c` (clock running).
    fn time_of(&self, c: f64) -> f64 {
        self.t_anchor + (c - self.c_anchor) / self.clk_hz
    }
    /// (whole seconds counted since `run_from`, SS) at cycle count `c`.
    fn count(&self, c: f64) -> (u64, u32) {
        let Some(start) = self.run_from else {
            return (0, self.cal_ss);
        };
        if c < start {
            return (0, self.cal_ss);
        }
        let k = ((c - start) / self.div_a()).floor() as u64;
        if let Some(mode) = self.rtc3_mode.filter(|m| m & 0x300 != 0) {
            let stride = 1u64 << (8 + ((mode >> 10) & 7));
            let seconds = if mode & 0x300 == 0x200 {
                (k + stride - 1 - u64::from(self.cal_ss) % stride) / stride
            } else {
                0
            };
            return (seconds, self.cal_ss.wrapping_sub(k as u32));
        }
        let (ss0, s1) = (self.cal_ss as u64, self.pred_s() as u64 + 1);
        if k <= ss0 {
            (0, (ss0 - k) as u32)
        } else {
            let k2 = k - ss0 - 1;
            (1 + k2 / s1, (s1 - 1 - k2 % s1) as u32)
        }
    }
    /// Cycle count of the next second increment after cycle count `c` (None: stopped).
    fn next_second(&self, c: f64) -> Option<f64> {
        let start = self.run_from?;
        let a = self.div_a();
        let (ss0, s1) = (self.cal_ss as u64, self.pred_s() as u64 + 1);
        let k = if c < start {
            None
        } else {
            Some(((c - start) / a).floor() as u64)
        };
        let next = match k {
            Some(k) if k > ss0 => ss0 + 1 + ((k - ss0 - 1) / s1 + 1) * s1,
            _ => ss0 + 1,
        };
        Some(start + next as f64 * a)
    }
    fn cal_at(&self, secs: u64) -> Cal {
        let mut cal = Cal::from_regs(self.cal_tr, self.cal_dr, self.fmt12());
        cal.add_secs(secs);
        cal
    }
    /// Calendar counters (SS, TR, DR) at cycle count `c`.
    fn calendar(&self, c: f64) -> (u32, u32, u32) {
        let (n, ss) = self.count(c);
        if n == 0 {
            return (ss, self.cal_tr, self.cal_dr);
        }
        let (tr, dr) = self.cal_at(n).to_regs(self.fmt12());
        (ss, tr, dr)
    }
    /// Shadow registers (SS, TR, DR): frozen until RSF=1 sync copy (RM0090 26.3.6),
    /// starting at reset values (0, 0, DR_RESET) after backup/system reset.
    fn shadow(&self, c: f64) -> (u32, u32, u32) {
        self.shadow_frozen.unwrap_or_else(|| self.calendar(c))
    }
    fn wut_period(&self) -> f64 {
        let ws = self.cr & 7;
        let wut = self.wutr as f64;
        let spre = self.div_a() * (self.pred_s() + 1) as f64;
        match ws {
            0..=3 => (wut + 1.0) * (16u32 >> ws) as f64,
            4 | 5 => (wut + 1.0) * spre,
            _ => (wut + 65_536.0 + 1.0) * spre,
        }
    }

    pub fn set_time(&mut self, position: u64, seconds: f64, hz: u64) {
        self.time = WallClock {
            position,
            seconds,
            hz,
        };
    }
    pub fn set_supply(&mut self, on: bool) {
        self.dbp = on;
    }
    pub fn set_clock(&mut self, on: bool, hz: f64, t: f64) {
        let c = self.sync(t);
        self.c_anchor = c;
        self.t_anchor = t;
        self.clk_on = on && hz > 0.0;
        self.clk_hz = hz;
    }
    pub fn system_reset(&mut self, position: u64) {
        let c = self.sync(self.time.at(position));
        self.system_reset_at(c);
    }
    fn sync(&mut self, t: f64) -> f64 {
        let c = self.cycles(t);
        self.update(c);
        c
    }
    fn update(&mut self, c: f64) {
        self.initf.update(c);
        self.alrawf.update(c);
        self.alrbwf.update(c);
        self.wutwf.update(c);
        if let Some(at) = self.rsf_at {
            if c >= at {
                self.rsf = true;
                self.rsf_at = None;
                self.shadow_frozen = None;
            }
        }
        if let Some(next) = self.wut_next {
            if c >= next {
                self.flags |= WUTF;
                let p = self.wut_period();
                self.wut_next = Some(next + (((c - next) / p).floor() + 1.0) * p);
            }
        }
        if self.rtc3_mode.is_none() {
            self.check_alarms(c);
        }
    }
    /// Compare the alarms at every second increment up to cycle count `c`.
    fn check_alarms(&mut self, c: f64) {
        let (n, _) = self.count(c);
        if self.cr & (ALRAE | ALRBE) == 0 || self.run_from.is_none() || n <= self.alarm_secs {
            self.alarm_secs = self.alarm_secs.max(n);
            return;
        }
        let fmt = self.fmt12();
        let mut cal = match self.alarm_cal {
            Some((s, cal)) if s == self.alarm_secs => cal,
            _ => self.cal_at(self.alarm_secs),
        };
        while self.alarm_secs < n {
            cal.add_secs(1);
            self.alarm_secs += 1;
            let (tr, dr) = cal.to_regs(fmt);
            if self.cr & ALRAE != 0 && alarm_match(self.alrmar, tr, dr) {
                self.flags |= ALRAF;
            }
            if self.cr & ALRBE != 0 && alarm_match(self.alrmbr, tr, dr) {
                self.flags |= ALRBF;
            }
        }
        self.alarm_cal = Some((self.alarm_secs, cal));
    }
    /// The calendar restarts counting at cycle count `start` from cal_tr / cal_dr / cal_ss.
    fn rebase(&mut self, start: Option<f64>) {
        self.run_from = start;
        self.alarm_secs = 0;
        self.alarm_cal = None;
    }
    fn retarget(&mut self, c: f64) {
        let (cr, init) = (self.cr, self.init);
        self.alrawf.target(cr & ALRAE == 0 && !init, c);
        self.alrbwf.target(cr & ALRBE == 0 && !init, c);
        self.wutwf.target(cr & WUTE == 0, c);
    }
    fn enter_init(&mut self, c: f64) {
        let frozen = self.shadow(c);
        let (ss, tr, dr) = self.calendar(c);
        (self.cal_ss, self.cal_tr, self.cal_dr) = (ss, tr, dr);
        self.rebase(None);
        self.init = true;
        self.initf.target(true, c);
        self.rsf = false;
        self.rsf_at = None;
        self.shadow_frozen = Some(frozen);
        self.lock_tr = None;
        self.lock_dr = None;
        // ALRxWF "cleared by hardware in initialization mode" (26.6.4): at once
        self.alrawf = Synced::new(false);
        self.alrbwf = Synced::new(false);
        self.retarget(c);
    }
    fn exit_init(&mut self, c: f64) {
        self.init = false;
        self.initf = Synced::new(false);
        self.cal_ss = if self.rtc3_mode.is_some_and(|m| m & 0x300 != 0) {
            u32::MAX
        } else {
            self.pred_s()
        };
        self.rebase(Some(c + RESTART_CYC));
        if self.cr & BYPSHAD == 0 {
            self.rsf_at = Some(c + RESTART_CYC + SYNC_CYC);
        }
        self.retarget(c);
    }
    /// System reset (RM0090 26.3.7, 26.6.4): INIT, INITF, RSF and the shadow registers only.
    fn system_reset_at(&mut self, c: f64) {
        if self.init {
            self.exit_init(c);
        }
        self.initf = Synced::new(false);
        self.rsf = false;
        self.rsf_at = if self.cr & BYPSHAD == 0 {
            Some(c + SYNC_CYC)
        } else {
            None
        };
        self.shadow_frozen = (self.cr & BYPSHAD == 0).then_some((0, 0, DR_RESET));
        self.lock_tr = None;
        self.lock_dr = None;
    }
    fn isr(&self, c: f64) -> u32 {
        let mut v = self.flags & ISR_FLAGS;
        if self.init {
            v |= INIT;
        }
        if self.initf.val {
            v |= INITF;
        }
        if self.rsf {
            v |= RSF;
        }
        if (self.calendar(c).2 >> 16) & 0xff != 0 {
            v |= INITS;
        }
        if self.wutwf.val {
            v |= WUTWF;
        }
        if self.alrbwf.val {
            v |= ALRBWF;
        }
        if self.alrawf.val {
            v |= ALRAWF;
        }
        v
    }
    fn in_init(&self) -> bool {
        self.init && self.initf.val
    }

    fn read_reg(&mut self, off: u32, t: f64, side_effects: bool) -> u32 {
        let c = self.sync(t);
        let direct = self.cr & BYPSHAD != 0;
        match off {
            0x00 => {
                if direct {
                    return self.calendar(c).1;
                }
                let (_, tr, dr) = self.shadow(c);
                let v = self.lock_tr.unwrap_or(tr);
                if side_effects && self.lock_dr.is_none() {
                    self.lock_dr = Some(dr);
                }
                v
            }
            0x04 => {
                if direct {
                    return self.calendar(c).2;
                }
                let v = self.lock_dr.unwrap_or(self.shadow(c).2);
                if side_effects {
                    self.lock_tr = None;
                    self.lock_dr = None;
                }
                v
            }
            0x28 => {
                if direct {
                    return self.calendar(c).0;
                }
                let (ss, tr, dr) = self.shadow(c);
                if side_effects && self.lock_dr.is_none() {
                    self.lock_tr = Some(tr);
                    self.lock_dr = Some(dr);
                }
                ss
            }
            0x08 => self.cr,
            0x0c => self.isr(c),
            0x10 => self.prer,
            0x14 => self.wutr,
            0x18 => self.calibr,
            0x1c => self.alrmar,
            0x20 => self.alrmbr,
            0x24 | 0x2c => 0, // WPR, SHIFTR: write only
            0x30..=0x38 => 0, // TSTR, TSDR, TSSSR: no time stamp event ever recorded
            0x3c => self.calr,
            0x40 => self.tafcr,
            0x44 => self.alrmassr,
            0x48 => self.alrmbssr,
            0x50..=0x9c => self.bkp[((off - 0x50) / 4) as usize],
            _ => {
                self.limitation = Some(AccessLimitation::RegisterNotModeled);
                0
            }
        }
    }

    fn lost(&mut self, _t: f64, _off: u32, _v: u32, _why: &str) {
        self.limitation = Some(AccessLimitation::WriteProtected);
    }
    fn write_reg(&mut self, off: u32, v: u32, t: f64) {
        let c = self.sync(t);
        if !self.dbp {
            self.lost(
                t,
                off,
                v,
                "backup domain write protected (set PWR_CR.DBP first, RM0090 5.1.2)",
            );
            return;
        }
        let unlocked = self.wpr == 2;
        match off {
            // WPR: 0xCA, 0x53 unlocks; any other key locks (26.3.5)
            0x24 => {
                self.wpr = match (self.wpr, v & 0xff) {
                    (_, 0xca) => 1,
                    (1, 0x53) => 2,
                    _ => 0,
                };
                return;
            }
            0x50..=0x9c => {
                self.bkp[((off - 0x50) / 4) as usize] = v;
                return;
            }
            0x40 => {
                self.partial(v, 0x7ff9f);
                self.tafcr = v & TAFCR_MASK;
                return;
            }
            0x0c if !unlocked => {
                // only ISR[13:8] (rc_w0) is writable while protected
                self.flags &= !(!v & ISR_UNPROTECTED);
                if (v & INIT != 0) != self.init || (v & RSF == 0 && self.rsf) {
                    self.lost(
                        t,
                        off,
                        v,
                        "ISR.INIT/RSF write protected (write 0xCA, 0x53 to RTC_WPR first)",
                    );
                }
                return;
            }
            0x00..=0x48 if !unlocked => {
                self.lost(
                    t,
                    off,
                    v,
                    "registers write protected (write 0xCA, 0x53 to RTC_WPR first)",
                );
                return;
            }
            _ => {}
        }
        match off {
            0x00 | 0x04 | 0x10 | 0x18 if !self.in_init() => {
                self.lost(
                    t,
                    off,
                    v,
                    "TR/DR/PRER/CALIBR writable in initialization mode only (ISR.INIT = INITF = 1)",
                );
            }
            0x00 | 0x04 => {
                if off == 0 {
                    self.cal_tr = v & TR_MASK
                } else {
                    self.cal_dr = v & DR_MASK
                }
                self.alarm_cal = None;
                self.lock_tr = None;
                self.lock_dr = None;
            }
            0x10 => self.prer = v & PRER_MASK,
            0x18 => {
                self.partial(v, 0x9f);
                self.calibr = v & 0x9f;
            }
            0x08 => self.write_cr(v, c, t),
            0x0c => {
                self.flags &= !(!v & ISR_FLAGS);
                if v & RSF == 0 {
                    if self.cr & BYPSHAD == 0 && self.shadow_frozen.is_none() {
                        self.shadow_frozen = Some(self.calendar(c));
                    }
                    self.rsf = false;
                    self.rsf_at = (!self.init && self.cr & BYPSHAD == 0).then_some(c + SYNC_CYC);
                }
                match (v & INIT != 0, self.init) {
                    (true, false) => self.enter_init(c),
                    (false, true) => self.exit_init(c),
                    _ => {}
                }
            }
            0x14 => {
                if self.wutwf.val {
                    self.wutr = v & 0xffff;
                } else {
                    self.lost(
                        t,
                        off,
                        v,
                        "WUTR writable only while ISR.WUTWF = 1 (clear CR.WUTE and wait for WUTWF)",
                    );
                }
            }
            0x1c | 0x20 => {
                let a = off == 0x1c;
                if (if a { self.alrawf.val } else { self.alrbwf.val }) || self.in_init() {
                    if a {
                        self.alrmar = v
                    } else {
                        self.alrmbr = v
                    }
                } else {
                    self.lost(
                        t,
                        off,
                        v,
                        "ALRMxR writable only while ISR.ALRxWF = 1 or in initialization mode",
                    );
                }
            }
            0x44 | 0x48 => {
                let a = off == 0x44;
                if self.cr & if a { ALRAE } else { ALRBE } == 0 || self.in_init() {
                    self.partial(v, 0xf000000);
                    if a {
                        self.alrmassr = v & 0x0f00_7fff
                    } else {
                        self.alrmbssr = v & 0x0f00_7fff
                    }
                } else {
                    self.lost(
                        t,
                        off,
                        v,
                        "ALRMxSSR writable only while CR.ALRxE = 0 or in initialization mode",
                    );
                }
            }
            0x2c => self.partial(v, 0x80007fff),
            0x3c => {
                self.partial(v, 0xe1ff);
                self.calr = v & 0xe1ff;
            }
            0x28 | 0x30..=0x38 => {} // read only
            _ => self.limitation = Some(AccessLimitation::RegisterNotModeled),
        }
    }

    fn write_cr(&mut self, v: u32, c: f64, t: f64) {
        let old = self.cr;
        let mut v = if self.rtc3_mode.is_some() {
            v
        } else {
            v & 0x00ff_ffff
        };
        let init_only = if self.rtc3_mode.is_some() {
            CR_INIT_ONLY & !(1 << 7)
        } else {
            CR_INIT_ONLY
        };
        self.partial(v, 0xfb0898);
        if !self.in_init() && (v ^ old) & init_only != 0 {
            self.lost(
                t,
                0x08,
                v,
                "CR.FMT/DCE/REFCKON writable in initialization mode only (kept)",
            );
            v = (v & !init_only) | (old & init_only);
        }
        if (v ^ old) & 7 != 0 && !(old & WUTE == 0 && self.wutwf.val) {
            self.lost(
                t,
                0x08,
                v,
                "CR.WUCKSEL writable only while WUTE = 0 and ISR.WUTWF = 1 (kept)",
            );
            v = (v & !7) | (old & 7);
        }
        // SUB1H / ADD1H always read 0
        self.cr = v & !(3 << 16);
        if (v ^ old) & BYPSHAD != 0 {
            if v & BYPSHAD != 0 {
                self.rsf = false;
                self.rsf_at = None;
                self.shadow_frozen = None;
                self.lock_tr = None;
                self.lock_dr = None;
            } else {
                if self.shadow_frozen.is_none() {
                    self.shadow_frozen = Some((0, 0, DR_RESET));
                }
                if !self.init {
                    self.rsf_at = Some(c + SYNC_CYC);
                }
            }
        }
        match (v & WUTE != 0, old & WUTE != 0) {
            (true, false) => self.wut_next = Some(c + self.wut_period()),
            (false, true) => self.wut_next = None,
            _ => {}
        }
        self.retarget(c);
    }

    fn partial(&mut self, v: u32, mask: u32) {
        if v & mask != 0 {
            self.limitation = Some(AccessLimitation::BitsNotModeled { bits: v & mask });
        }
    }
    fn alarm_irq(&self) -> bool {
        (self.flags & ALRAF != 0 && self.cr & ALRAIE != 0)
            || (self.flags & ALRBF != 0 && self.cr & ALRBIE != 0)
    }
}

impl Default for Rtc {
    fn default() -> Self {
        Self::new()
    }
}
impl MmioDevice for Rtc {
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        super::access::check(o, a, 0x400)?;
        self.limitation = None;
        let v = self.read_reg(o & !3, self.time.at(a.position), true);
        Ok(super::access::extract(v, o, a.width))
    }
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        super::access::check(o, a, 0x400)?;
        let mut copy = self.clone();
        let v = copy.read_reg(o & !3, self.time.at(a.position), false);
        Ok(super::access::extract(v, o, a.width))
    }
    fn write(&mut self, o: u32, v: u32, a: Access) -> Result<Effects, AccessError> {
        super::access::check(o, a, 0x400)?;
        self.limitation = None;
        self.write_reg(
            o & !3,
            super::access::payload(v, o, a.width),
            self.time.at(a.position),
        );
        Ok(Effects::default())
    }
    fn access_limitation(&self, _: u32, _: Option<u32>, _: Access) -> Option<AccessLimitation> {
        self.limitation
    }
}
impl Timed for Rtc {
    fn next_deadline(&self) -> Option<u64> {
        if !self.clk_on {
            return None;
        }
        let c = self.cycles(self.time.seconds);
        let mut due = if self.cr & WUTIE != 0 && self.flags & WUTF == 0 {
            self.wut_next
        } else {
            None
        };
        let armed = |e, ie, f| self.cr & e != 0 && self.cr & ie != 0 && self.flags & f == 0;
        if self.rtc3_mode.is_none() && (armed(ALRAE, ALRAIE, ALRAF) || armed(ALRBE, ALRBIE, ALRBF))
        {
            if let Some(t) = self.next_second(c) {
                due = Some(due.map_or(t, |d| d.min(t)));
            }
        }
        // Synchronizers are explicit deadlines so IRQ/peek consumers see settled state.
        for t in [
            self.rsf_at,
            self.initf.pend.map(|x| x.1),
            self.alrawf.pend.map(|x| x.1),
            self.alrbwf.pend.map(|x| x.1),
            self.wutwf.pend.map(|x| x.1),
        ]
        .into_iter()
        .flatten()
        {
            due = Some(due.map_or(t, |d| d.min(t)));
        }
        self.time.deadline(self.time_of(due?))
    }
    fn on_deadline(&mut self) -> Effects {
        if let Some(p) = self.next_deadline() {
            let seconds = self.time.at(p);
            self.sync(seconds);
            self.time = WallClock {
                position: p,
                seconds,
                hz: self.time.hz,
            };
        }
        Effects::default()
    }
}
impl Rtc {
    pub fn irq_port(&self, p: u8) -> bool {
        match p {
            0 => self.alarm_irq(),
            1 => self.flags & WUTF != 0 && self.cr & WUTIE != 0,
            2 => {
                (self.flags & TSF != 0 && self.cr & TSIE != 0)
                    || (self.flags & (TAMP1F | TAMP2F) != 0 && self.tafcr & 4 != 0)
            }
            _ => false,
        }
    }
}
impl Resettable for Rtc {
    fn reset(&mut self, p: u64) {
        let time = WallClock {
            position: p,
            seconds: self.time.at(p),
            hz: self.time.hz,
        };
        *self = Self::new();
        self.time = time;
        self.t_anchor = time.seconds;
    }
}

// RTC3 shares the calendar, shadow latch and RTCCLK synchronizers with RTC2.
#[path = "rtc_u5.rs"]
pub mod u5;
