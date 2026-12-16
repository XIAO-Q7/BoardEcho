//! ESP32-S3 LCD_CAM. APB programming, synchronized parameters, and live
//! serializers are separate: in particular UPDATE never launches a transfer.
use super::{
    gdma,
    pads::{Pads, Signals},
};
use std::collections::VecDeque;
mod camera;
mod transmit;
use camera::Receiver;
use transmit::Transmitter;
pub(in crate::chip::esp32s3) const BASE: u64 = 0x6004_1000;
const START: u32 = 1 << 27;
const CAM_START: u32 = 1 << 29;
const USER_MASK: u32 = 0xefe83fff & !START;
const MISC_MASK: u32 = 0xf7fffffe;
const CAM_MASK: u32 = 0x7fffffef;
const CTRL1_MASK: u32 = 0x3fffffff & !CAM_START;
fn bit(v: u32, n: u32) -> bool {
    v & (1 << n) != 0
}

// All clocks share the 480 MHz system quantum. Retain the fraction across
// half-cycles (rounding each half-cycle independently drifts on long frames).
#[derive(Clone, Copy, PartialEq, Default)]
struct Divider {
    rem: u64,
}
fn ratio(clock: u32, pll: u64, pixel: bool) -> Option<(u64, u64)> {
    let source = match clock >> 29 & 3 {
        1 => 12,
        2 => pll,
        3 => 3,
        _ => return None,
    };
    let n = match clock >> 9 & 255 {
        0 => 256,
        1 => 2,
        n => n,
    } as u64;
    let a = (clock >> 23 & 63) as u64;
    let b = (clock >> 17 & 63) as u64;
    if b != 0 && b >= a {
        return None;
    }
    let a = if b == 0 { 1 } else { a };
    let mo = if pixel && !bit(clock, 6) {
        u64::from(clock & 63) + 1
    } else {
        1
    };
    Some((source * (n * a + b) * mo, 2 * a))
}
impl Divider {
    fn next(&mut self, ratio: (u64, u64)) -> u64 {
        let n = ratio.0 + self.rem % ratio.1;
        self.rem = n % ratio.1;
        n / ratio.1
    }
}
#[derive(Clone, Copy, PartialEq)]
struct LcdConfig {
    conv: u32,
    user: u32,
    misc: u32,
    ctrl: u32,
    size: u32,
    sync: u32,
    cmd: u32,
    delay: u32,
    lanes: u32,
}
impl Default for LcdConfig {
    fn default() -> Self {
        Self {
            conv: 0,
            user: 0,
            misc: 0x22,
            ctrl: 0,
            size: 0,
            sync: 0,
            cmd: 0,
            delay: 0,
            lanes: 0,
        }
    }
}
impl LcdConfig {
    fn width(self) -> usize {
        1 + usize::from(bit(self.user, 23))
    }
    fn rgb(self) -> bool {
        bit(self.ctrl, 31)
    }
    fn masked(self) -> bool {
        self.conv & !0xfff00000 == 0
            && self.user & !USER_MASK == 0
            && self.misc & !MISC_MASK == 0
            && self.sync & !0xffff03ff == 0
            && self.delay < 256
    }
    fn geometry(self) -> [u32; 8] {
        [
            (self.size >> 20) + 1,
            (self.ctrl >> 21 & 1023) + 1,
            (self.ctrl & 2047) + 1,
            (self.size & 255) + 1,
            (self.size >> 8 & 4095) + 1,
            (self.ctrl >> 11 & 1023) + 1,
            (self.sync >> 16 & 127) + 1,
            (self.sync & 127) + 1,
        ]
    }
    fn supported(self) -> bool {
        let [ht, vt, h0, v0, ha, va, hs, vs] = self.geometry();
        self.conv & ((1 << 31) | (1 << 21)) == 0
            && (self.lanes & (self.lanes >> 1) & 0x55555555) == 0
            && (self.delay & (self.delay >> 1) & 0x55) == 0
            && (!self.rgb()
                || h0 + ha <= ht && v0 + va <= vt && vs <= v0 && hs <= ht && self.sync >> 24 < ht)
    }
}
#[derive(Clone, Copy, Default, PartialEq)]
struct CamConfig {
    ctrl: u32,
    cfg: u32,
    conv: u32,
}
impl CamConfig {
    fn masked(self) -> bool {
        self.ctrl & !CAM_MASK == 0 && self.cfg & !CTRL1_MASK == 0 && self.conv & !0xffe00000 == 0
    }
    fn width(self) -> usize {
        1 + usize::from(bit(self.cfg, 24))
    }
}
#[derive(Clone, PartialEq)]
pub(in crate::chip::esp32s3) struct LcdCam {
    mask: [u64; 4],
    last: Signals,
    dirty: bool,
    clock: u32,
    date: u32,
    ena: u32,
    raw: u32,
    lcd: LcdConfig,
    latched: LcdConfig,
    tx: Transmitter,
    cam: CamConfig,
    cam_latch: CamConfig,
    rx: Receiver,
    xclk: bool,
    xdue: Option<u64>,
    xdiv: Divider,
}
impl Default for LcdCam {
    fn default() -> Self {
        Self {
            mask: [0; 4],
            last: Default::default(),
            dirty: false,
            clock: 0,
            date: 0x02003020,
            ena: 0,
            raw: 0,
            lcd: Default::default(),
            latched: Default::default(),
            tx: Default::default(),
            cam: Default::default(),
            cam_latch: Default::default(),
            rx: Default::default(),
            xclk: false,
            xdue: None,
            xdiv: Default::default(),
        }
    }
}
impl LcdCam {
    pub fn peek(&self, off: u64) -> Option<u32> {
        Some(match off {
            0 => self.clock,
            4 => self.cam.ctrl,
            8 => self.cam.cfg | (u32::from(self.rx.run) * CAM_START),
            12 => self.cam.conv,
            16 => self.lcd.conv,
            20 => self.lcd.user | (u32::from(self.tx.running()) * START),
            24 => self.lcd.misc,
            28 => self.lcd.ctrl,
            32 => self.lcd.size,
            36 => self.lcd.sync,
            40 => self.lcd.cmd,
            48 => self.lcd.delay,
            56 => self.lcd.lanes,
            100 => self.ena,
            104 => self.raw,
            108 => self.ena & self.raw,
            252 => self.date,
            _ => return None,
        })
    }
    pub fn write(&mut self, off: u64, v: u32, now: u64, pll: u64) -> Result<(), &'static str> {
        match off {
            0 => {
                if self.tx.running() && ratio(v, pll, true).is_none() {
                    return Err("invalid LCD clock during transfer");
                }
                self.clock = v;
                if !self.tx.running() {
                    self.tx.idle_clock(v)
                }
            }
            4 => {
                self.cam.ctrl = v & CAM_MASK;
                if bit(v, 4) {
                    self.cam_latch = self.cam
                }
            }
            8 => {
                self.cam.cfg = v & CTRL1_MASK;
                if bit(v, 30) {
                    self.rx = Default::default()
                }
                if bit(v, 31) {
                    self.rx.flush()
                }
                if v & CAM_START != 0 && !bit(v, 30) {
                    if !self.rx.run {
                        if bit(self.cam_latch.conv, 31)
                            || ratio(self.cam_latch.ctrl, pll, false).is_none()
                        {
                            return Err("unsupported DVP capture configuration");
                        }
                        self.rx.start(self.cam_latch);
                    }
                } else {
                    self.rx.stop()
                }
            }
            12 => self.cam.conv = v & 0xffe00000,
            16 => self.lcd.conv = v & 0xfff00000,
            20 => {
                self.lcd.user = v & USER_MASK;
                if bit(v, 20) {
                    self.latched = self.lcd
                }
                if bit(v, 28) {
                    self.tx = Default::default();
                    self.tx.idle_clock(self.clock)
                } else if v & START != 0 && !self.tx.running() {
                    if !self.latched.supported() || ratio(self.clock, pll, true).is_none() {
                        return Err("unsupported LCD transfer configuration");
                    }
                    self.tx.start(self.latched, self.clock, pll, now);
                } else if v & START == 0 {
                    self.tx.stop(self.clock)
                }
            }
            24 => {
                self.lcd.misc = v & MISC_MASK;
                if bit(v, 27) {
                    self.tx.flush()
                }
            }
            28 => self.lcd.ctrl = v,
            32 => self.lcd.size = v,
            36 => self.lcd.sync = v & 0xffff03ff,
            40 => self.lcd.cmd = v,
            48 => self.lcd.delay = v & 255,
            56 => self.lcd.lanes = v,
            100 => self.ena = v & 15,
            112 => self.raw &= !(v & 15),
            252 => self.date = v & 0x0fffffff,
            _ => return Err("unknown or read-only LCD_CAM register"),
        }
        Ok(())
    }
    pub fn irq(&self) -> bool {
        self.raw & self.ena != 0
    }
    pub fn listen(&self) -> bool {
        self.rx.run
    }
    pub fn outputs(&self, s: &mut Signals) {
        self.tx.outputs(s);
        s.set(149, self.xclk, self.xdue.is_some())
    }
    pub fn configure_xclk(&mut self, exposed: bool, now: u64, pll: u64) {
        if let Some(r) = ratio(self.cam.ctrl, pll, false).filter(|_| exposed) {
            if self.xdue.is_none() {
                self.xdue = Some(now + self.xdiv.next(r))
            }
        } else {
            self.xdue = None;
            self.xclk = false;
            self.xdiv = Default::default()
        }
    }
    pub fn due(&self) -> Option<u64> {
        [
            self.tx.due,
            self.xdue,
            self.rx.filter,
            self.tx.delayed_due(),
        ]
        .into_iter()
        .flatten()
        .min()
    }
    pub fn gate(&mut self, now: u64, on: bool) {
        let rebase = |q: &mut Option<u64>| {
            if let Some(v) = q {
                *v = if on { now + *v } else { v.saturating_sub(now) }
            }
        };
        rebase(&mut self.tx.due);
        rebase(&mut self.rx.filter);
        rebase(&mut self.xdue);
        for d in &mut self.tx.delayed {
            rebase(d)
        }
        self.rx.seed = true;
    }
    pub fn event(&mut self, now: u64, pll: u64) {
        if self.tx.due == Some(now) {
            self.tx
                .edge(self.clock, pll, self.latched, now, &mut self.raw)
        }
        self.tx.publish_delayed(now);
        if self.xdue == Some(now) {
            self.xclk = !self.xclk;
            self.xdue = ratio(self.cam.ctrl, pll, false).map(|r| now + self.xdiv.next(r))
        }
    }
    pub fn route(&mut self, p: &Pads) {
        self.mask = self.input_mask(p);
        self.dirty = self.listen();
        if !self.listen() {
            self.last = Signals::default()
        }
    }
    pub fn input_mask(&self, p: &Pads) -> [u64; 4] {
        let mut m = [0; 4];
        if self.listen() {
            for i in 149..=152 {
                p.input_drivers(i, &mut m)
            }
        }
        m
    }
    pub fn route_valid(&self, p: &Pads) -> bool {
        self.mask == self.input_mask(p)
    }
    pub fn dirty(&mut self) {
        self.dirty = true
    }
    pub fn changed(&self, s: &Signals, now: u64) -> bool {
        self.dirty || self.last != s.masked(self.mask) || self.rx.filter == Some(now)
    }
    pub fn rebind(&mut self) {
        self.rx.seed = true;
        self.rx.filter = None
    }
    pub fn sample(&mut self, pads: &Pads, s: &Signals, now: u64, pll: u64) {
        self.last = s.masked(self.mask);
        self.dirty = false;
        self.rx.sample(pads, s, now, pll, &mut self.raw);
        if !self.listen() {
            self.route(pads)
        }
    }
    pub fn cancel(&mut self, mask: u8) {
        if mask & 1 != 0 {
            self.rx.flush()
        }
        if mask & 2 != 0 {
            self.tx.flush()
        }
    }
    pub fn dma(&mut self, g: &mut gdma::Gdma, now: u64, pll: u64) {
        let c = if self.tx.running() {
            self.tx.cfg
        } else {
            self.lcd
        };
        let capacity = ((c.misc >> 1 & 31) as usize).clamp(1, 17) * c.width();
        while self.tx.fifo.len() < capacity.max(2) {
            let Some(b) = g.pop_lcd() else { break };
            self.tx.fifo.push_back(b);
        }
        self.tx.wake(self.clock, pll, now);
        if self.rx.run && bit(self.rx.cfg.ctrl, 0) && g.lcd_rx_full() {
            self.rx.stop()
        }
        while let Some(&(b, eof)) = self.rx.fifo.front() {
            match g.available(5, false) {
                gdma::Availability::Ready => {
                    g.receive(5, b, eof);
                    self.rx.fifo.pop_front();
                }
                gdma::Availability::Exhausted => {
                    g.missed_rx(5);
                    break;
                }
                gdma::Availability::Waiting => break,
            }
        }
    }
    pub fn valid(&self, now: u64, on: bool, pll: u64) -> bool {
        self.raw | self.ena < 16
            && self.date < 1 << 28
            && self.lcd.masked()
            && self.latched.masked()
            && self.cam.masked()
            && self.cam_latch.masked()
            && self.tx.valid(self.clock, pll)
            && self.rx.valid(pll)
            && self.xdiv.rem < 126
            && self
                .xdue
                .is_none_or(|_| ratio(self.cam.ctrl, pll, false).is_some())
            && self
                .due()
                .is_none_or(|q| if on { q >= now } else { q <= 12 * 257 * 64 })
    }
}

#[cfg(test)]
impl LcdCam {
    pub(in crate::chip::esp32s3) fn corrupt(&mut self, field: usize) {
        match field {
            0 => self.raw |= 16,
            1 => self.latched.delay |= 256,
            2 => self.cam_latch.cfg |= CAM_START,
            3 => self.tx.delayed[0] = Some(0),
            4 => self.rx.fifo.resize(40, (0, false)),
            5 => self.mask[0] ^= 1,
            6 => self.xdiv.rem = 126,
            _ => unreachable!(),
        }
    }
}
