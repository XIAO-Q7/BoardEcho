//! Two independent audio clock domains per controller. The endpoint only sees
//! bytes. Slot alignment is determined by BCK and WS, never descriptor boundaries.
mod clock;
mod format;
use super::{
    gdma::{Availability, Gdma},
    pads::Signals,
};
use clock::Divider;
use format::Format;
use std::collections::VecDeque;
pub(in crate::chip::esp32s3) const BASE: [u64; 2] = [0x6000_f000, 0x6002_d000];
pub(in crate::chip::esp32s3) const GATE: [u8; 2] = [4, 21];
pub(in crate::chip::esp32s3) const MCLK: [u8; 2] = [23, 21];
// RX BCK/WS, TX BCK/WS, serial data (separate input/output spaces).
pub(in crate::chip::esp32s3) const LINES: [[u8; 5]; 2] =
    [[26, 27, 22, 24, 25], [31, 32, 28, 29, 30]];
const CAP: usize = 256;
const START: u32 = 4;
const UPDATE: u32 = 256;
fn reg(i: usize, off: u32) -> Option<(u32, u32)> {
    Some(match off {
        0x0c | 0x10 | 0x14 | 0x18 => (0, 15),
        0x20 => (0x9600, if i == 0 { 0x7fffaf } else { 0x1fffaf }),
        0x24 => (0xb200, 0xf1fbfef),
        0x28 => (0x2f3de300, 0x3fffffff),
        0x2c => (0x6f3de300, 0x7fffffff),
        0x30 | 0x34 => (2, 0x3c0000ff),
        0x38 | 0x3c => (512, 0xfffffff),
        0x40 if i == 0 => (0x4aa004, 0x3ffffff),
        0x44 if i == 0 => (0x3f783c0, 0x3ffffff),
        0x40 => (0, 0),
        0x50 => (65535, 0xfffff),
        0x54 => (65535, 0x1fffff),
        0x58 => (0, if i == 0 { 0x33333333 } else { 0x33330003 }),
        0x5c => (0, 0x33330033),
        0x60 => (0x810, 4095),
        0x64 => (64, 4095),
        0x68 => (0, u32::MAX),
        0x6c => (1, 1),
        0x80 => (0x2009070, 0xfffffff),
        _ => return None,
    })
}

/// RX block position travels with the byte even when software resets the shifter
/// with old data still present in the AFIFO. TX data has no local EOF.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Octet {
    data: u8,
    index: u16,
    period: u16,
    eof: bool,
}
impl Octet {
    fn tx(data: u8) -> Self {
        Self {
            data,
            index: 0,
            period: 0,
            eof: false,
        }
    }
}
#[derive(Clone, PartialEq, Debug)]
struct Direction {
    applied: Format,
    pending: Option<Format>,
    run: bool,
    div: Option<Divider>,
    frozen: Option<Divider>,
    epoch: u64,
    elapsed: u64,
    ext: Option<bool>,
    edge: Option<u64>,
    update: Option<u64>,
    visible: bool,
    mclk: bool,
    bck: bool,
    ws: bool,
    sd: bool,
    last_bck: Option<bool>,
    last_ws: Option<bool>,
    synced: bool,
    pos: u32,
    partial: u32,
    history: bool,
    final_bit_on_sd: bool,
    frame: [u32; 16],
    previous: u32,
    have_frame: bool,
    starved: bool,
    tail: bool,
    stopping: bool,
    fifo: VecDeque<Octet>,
    bytes: u16,
    accepted: bool,
    overruns: u64,
    watchdog: Option<u64>,
    apb: u64,
    last_sample: Option<u64>,
    expired: bool,
    credit: u64,
    service: Option<u64>,
}
impl Default for Direction {
    fn default() -> Self {
        Self {
            applied: Format::default(),
            pending: None,
            run: false,
            div: None,
            frozen: None,
            epoch: 0,
            elapsed: 0,
            ext: None,
            edge: None,
            update: None,
            visible: false,
            mclk: false,
            bck: true,
            ws: true,
            sd: false,
            last_bck: None,
            last_ws: None,
            synced: false,
            pos: 0,
            partial: 0,
            history: false,
            final_bit_on_sd: false,
            frame: [0; 16],
            previous: 0,
            have_frame: false,
            starved: false,
            tail: false,
            stopping: false,
            fifo: VecDeque::with_capacity(CAP),
            bytes: 0,
            accepted: false,
            overruns: 0,
            watchdog: None,
            apb: 0,
            last_sample: None,
            expired: false,
            credit: 0,
            service: None,
        }
    }
}
impl Direction {
    fn phase(&self, now: u64) -> u64 {
        if self.div.is_some_and(|d| d.source != 0) {
            self.elapsed + (now - self.epoch)
        } else {
            self.elapsed
        }
    }
    fn half(&self, now: u64) -> u64 {
        self.div.map_or(0, |d| d.half(self.phase(now)))
    }
    fn due(&self, now: u64) -> Option<u64> {
        let d = self.div?;
        let half = self.visible.then(|| self.half(now) + 1);
        let edge = half.into_iter().chain(self.update).chain(self.edge).min();
        let clock = edge.filter(|_| d.source != 0).and_then(|h| {
            let remaining = d.offset(h).saturating_sub(self.phase(now).into());
            now.checked_add(remaining.try_into().ok()?)
        });
        clock
            .into_iter()
            .chain(self.watchdog)
            .chain(self.service)
            .min()
    }
    fn stop(&mut self) {
        self.run = false;
        self.last_sample = None;
        self.edge = None;
        self.watchdog = None;
        self.expired = false;
        self.pos = 0;
        self.synced = false;
        self.last_bck = None;
        self.last_ws = None;
        self.bck = true;
        self.ws = !self.applied.polarity();
        self.sd = false;
        self.have_frame = false;
        self.starved = false;
        self.partial = 0;
        self.history = false;
        self.stopping = false;
        self.final_bit_on_sd = false;
        self.tail = false;
    }
    fn prime(&mut self, tx: bool, now: u64) {
        if self.run
            && self.div.is_some()
            && self.edge.is_none()
            && !self.applied.slave()
            && (!tx || self.have_frame || self.fifo.len() >= self.applied.tx_bytes())
        {
            self.edge = Some(self.half(now) + self.applied.k());
        }
    }
    fn frame(&mut self) -> bool {
        let f = self.applied;
        if self.fifo.len() < f.tx_bytes() {
            return false;
        }
        for slot in 0..f.slots() {
            let enabled = f.mask() & (1 << slot) != 0;
            let mut datum = 0;
            if enabled || f.tdm & (1 << 20) != 0 {
                for j in 0..f.bytes() {
                    datum |= u32::from(self.fifo.pop_front().unwrap().data) << f.lane(j);
                }
            }
            if enabled {
                self.previous = f.to_wire(datum);
            }
            self.frame[slot as usize] = if enabled || f.conf & 64 != 0 {
                self.previous
            } else {
                f.to_wire(f.single)
            };
        }
        self.have_frame = true;
        true
    }
    // Return true on actual stop. Carry the shifted final bit across WS wrap.
    fn launch(&mut self) -> bool {
        let f = self.applied;
        // For Philips the last bit of the preceding frame is sampled one
        // rising edge into the next WS interval. The cold prehistory bit
        // does not complete a transfer.
        self.final_bit_on_sd =
            self.have_frame && (self.pos + f.frame() - f.shift()) % f.frame() == f.frame() - 1;
        if self.pos == 0 {
            self.tail = self.have_frame && self.frame[f.slots() as usize - 1] & 1 != 0;
            self.starved = !self.frame();
            if self.starved && (!self.have_frame || f.stop_mode() & 1 != 0) {
                if f.slave() {
                    self.frame = [0; 16];
                } else if f.shift() == 1 && self.have_frame {
                    self.stopping = true;
                } else {
                    self.stop();
                    return true;
                }
            }
        }
        let bit = (self.pos + f.frame() - f.shift()) % f.frame();
        self.sd = if self.pos == 0 && f.shift() != 0 {
            self.tail
        } else {
            self.frame[(bit / f.width()) as usize] & (1 << (f.width() - 1 - bit % f.width())) != 0
        };
        self.pos = (self.pos + 1) % f.frame();
        false
    }
    fn sample_launched_bit(&mut self) {
        self.history |= std::mem::take(&mut self.final_bit_on_sd);
    }
    fn align(&mut self, ws: Option<bool>) -> bool {
        let Some(level) = ws else {
            self.synced = false;
            self.last_ws = None;
            return false;
        };
        let sync = level == self.applied.polarity() && self.last_ws == Some(!level);
        self.last_ws = ws;
        if sync && (!self.synced || self.pos != 0) {
            self.pos = 0;
            self.partial = 0;
            self.history = false;
            self.synced = true;
        }
        self.synced
    }
    fn latch(&mut self, sd: bool) -> u32 {
        let f = self.applied;
        let bit = (self.pos + f.frame() - f.shift()) % f.frame();
        self.pos = (self.pos + 1) % f.frame();
        if !self.history && f.shift() != 0 {
            self.history = true;
            return 0;
        }
        self.partial = (self.partial << 1) | u32::from(sd);
        if bit % f.width() != f.width() - 1 {
            return 0;
        }
        let datum = f.unpack_slot(std::mem::take(&mut self.partial));
        if f.rx_mask() & (1 << (bit / f.width())) == 0 {
            return 0;
        }
        self.starved = self.fifo.len() + f.bytes() > CAP;
        if self.starved {
            self.overruns += 1;
            if f.stop_mode() == 2 {
                self.stop();
                return u32::from(self.accepted);
            }
            return 0;
        }
        self.accepted = true;
        let mut done = 0;
        for i in 0..f.bytes() {
            self.bytes += 1;
            let eof = self.bytes == f.threshold;
            self.fifo.push_back(Octet {
                data: (datum >> f.lane(i)) as u8,
                index: self.bytes,
                period: f.threshold,
                eof,
            });
            if eof {
                self.bytes = 0;
                done = 1;
                if f.stop_mode() == 1 {
                    self.stop();
                    break;
                }
            }
        }
        if self.fifo.len() == CAP && f.stop_mode() == 2 {
            self.stop();
            done = 1;
        }
        done
    }
}
#[derive(Clone, PartialEq, Debug)]
pub(in crate::chip::esp32s3) struct Unit {
    regs: [u32; 33],
    dirs: [Direction; 2],
    raw: u32,
}
impl Unit {
    pub fn new(i: usize) -> Self {
        let mut u = Self {
            regs: std::array::from_fn(|j| reg(i, 4 * j as u32).map_or(0, |v| v.0)),
            dirs: Default::default(),
            raw: 0,
        };
        for j in 0..2 {
            u.dirs[j].applied = u.format(j);
        }
        u
    }
    fn format(&self, j: usize) -> Format {
        Format {
            conf: self.regs[8 + j] & !0x107,
            conf1: self.regs[10 + j],
            tdm: self.regs[20 + j],
            timing: self.regs[22 + j],
            single: self.regs[26],
            threshold: self.regs[25] as u16,
        }
    }
    pub fn peek(&self, i: usize, off: u32) -> Option<u32> {
        reg(i, off)?;
        Some(match off {
            12 => self.raw,
            16 => self.raw & self.regs[5],
            0x18 => 0,
            0x6c => u32::from(!self.dirs[1].have_frame),
            0x20 | 0x24 => {
                let j = (off / 4 - 8) as usize;
                self.regs[8 + j]
                    | u32::from(self.dirs[j].pending.is_some()) << 8
                    | u32::from(self.dirs[j].run) << 2
            }
            _ => self.regs[off as usize / 4],
        })
    }
    fn validate_start(&self, j: usize) -> Result<(), &'static str> {
        let f = self.dirs[j].applied;
        f.validate(
            j == 1,
            if j == 1 {
                self.regs[16] & (1 << 25) != 0
            } else {
                f.conf & (1 << 21) != 0
            },
        )?;
        if self.dirs[j].pending.is_some() {
            return Err("I2S START before UPDATE completed");
        }
        Ok(())
    }
    pub fn write(
        &mut self,
        i: usize,
        off: u32,
        v: u32,
        now: u64,
        pll: u64,
    ) -> Result<(), &'static str> {
        let (_, m) = reg(i, off).ok_or("unknown I2S register")?;
        if matches!(off, 12 | 16 | 0x6c) {
            return Err("read-only I2S register");
        }
        if v & !m != 0 {
            return Err("reserved I2S register bits");
        }
        let n = off as usize / 4;
        if off == 0x40 && v & (1 << 25) != 0 && self.dirs[1].run {
            return Err("active I2S PDM conversion unsupported");
        }
        if off == 0x64 && self.dirs[0].run && v != self.regs[n] {
            return Err("I2S RX EOF changes require a stopped receiver");
        }
        if off == 0x60 && self.regs[n] != v {
            for d in &mut self.dirs {
                d.watchdog = None;
                d.expired = false;
            }
        }

        if off == 0x18 {
            self.raw &= !v;
            return Ok(());
        }
        if matches!(off, 0x30..=0x3c) {
            for j in 0..2 {
                let get = |idx| if idx == n { v } else { self.regs[idx] };
                if get(13) & (1 << 29) != 0
                    && get(12 + j) & (1 << 26) != 0
                    && (self.dirs[j].run || self.dirs[j].visible)
                {
                    Divider::decode(get(12 + j), get(14 + j), pll)?;
                }
            }
        }
        if matches!(off, 0x20 | 0x24) {
            let j = n - 8;
            if v & UPDATE != 0 && self.dirs[j].run {
                return Err("I2S live framing update unsupported");
            }
            if v & START != 0
                && v & 8 == 0
                && (self.regs[9] | if j == 1 { v } else { 0 }) & (1 << 27) != 0
                && self.dirs[1 - j].run
                && !self.dirs[1 - j].applied.slave()
            {
                return Err("ambiguous I2S loopback clock masters");
            }
            if v & START != 0 && v & 1 == 0 && !self.dirs[j].run {
                self.validate_start(j)?;
                Divider::decode(self.regs[12 + j], self.regs[14 + j], pll)?;
            }
            self.regs[n] = v & !0x107;
            let f = self.format(j);
            let d = &mut self.dirs[j];
            if v & 1 != 0 {
                d.stop();
                d.pending = None;
                d.update = None;
                d.bytes = 0;
                d.accepted = false;
                d.previous = 0;
            }
            if v & 2 != 0 {
                d.fifo.clear();
                d.partial = 0;
            }
            if v & UPDATE != 0 {
                d.pending = Some(f);
                d.update = d.div.map(|_| d.half(now) + 1);
            }
            if v & START != 0 && v & 1 == 0 {
                if !d.run {
                    d.run = true;
                    d.bck = true;
                    d.ws = !d.applied.polarity();
                    d.accepted = false;
                    d.last_bck = None;
                    d.last_ws = None;
                }
            } else if d.run {
                let done = if j == 0 {
                    d.accepted
                } else {
                    d.have_frame && d.history
                };
                // Stop holds the clock at the last committed polarity. Returning
                // a low BCK to high here would clock an extra bit into a peer.
                let (bck, ws) = (d.bck, d.ws);
                d.stop();
                d.bck = bck;
                d.ws = ws;
                self.raw |= u32::from(done) << j;
            }
        } else {
            self.regs[n] = v;
        }
        Ok(())
    }
    pub fn irq(&self) -> bool {
        self.raw & self.regs[5] != 0
    }
    fn timeout(&self, apb: u64) -> Option<u64> {
        let v = self.regs[24];
        (v & 2048 != 0)
            .then(|| 88000u64.div_ceil(1 << ((v >> 8) & 7)) * u64::from((v & 255).max(1)) * apb)
    }
    pub fn configure(
        &mut self,
        on: bool,
        exposed: bool,
        now: u64,
        pll: u64,
        apb: u64,
    ) -> Result<(), &'static str> {
        let timeout = self.timeout(apb);
        for j in 0..2 {
            let selected = j == usize::from(self.regs[12] & (1 << 29) == 0);
            let d = &mut self.dirs[j];
            let powered =
                on && self.regs[13] & (1 << 29) != 0 && self.regs[12 + j] & (1 << 26) != 0;
            let div = if powered {
                match Divider::decode(self.regs[12 + j], self.regs[14 + j], pll) {
                    Ok(c) => Some(c),
                    Err(e) if d.run || d.pending.is_some() || selected && exposed => return Err(e),
                    Err(_) => None,
                }
            } else {
                None
            };
            if d.apb != apb {
                if let Some(q) = d.watchdog {
                    if d.apb != 0 {
                        let base = if d.div.is_some() { now } else { 0 };
                        d.watchdog = Some(base + (q - base).div_ceil(d.apb) * apb);
                    }
                }
                if powered || d.watchdog.is_some() {
                    d.apb = apb;
                }
            }
            if div != d.div {
                d.last_sample = None;
                let t = d.phase(now);
                if div.is_none() {
                    d.frozen = d.div;
                    d.elapsed = t;
                    d.watchdog = d.watchdog.map(|q| q - now);
                } else if let Some(next) = div {
                    let old = d.div.or(d.frozen.take());
                    if let Some(elapsed) = old.and_then(|c| c.rebase(next, t)) {
                        d.elapsed = elapsed;
                    } else {
                        d.elapsed = 0;
                        d.edge = None;
                        d.update = None;
                    }
                    if d.div.is_none() {
                        d.watchdog = d.watchdog.map(|q| now + q);
                    }
                }
                d.epoch = now;
                d.div = div;
                d.ext = None;
                d.last_bck = None;
            }
            d.visible = div.is_some() && selected && exposed;
            d.mclk = d.visible && d.half(now) & 1 != 0;
            if div.is_some() {
                if d.pending.is_some() && d.update.is_none() {
                    d.update = Some(d.half(now) + 1);
                }
                if d.run && !d.expired && d.watchdog.is_none() {
                    d.watchdog = timeout.map(|q| now + q);
                }
                if timeout.is_none() {
                    d.watchdog = None;
                }
                d.prime(j == 1, now);
            } else {
                d.service = None;
            }
        }
        Ok(())
    }
    pub fn due(&self, _i: usize, now: u64) -> Option<u64> {
        (0..2)
            .filter_map(|j| {
                let d = &self.dirs[j];
                if d.div.is_none()
                    || !d.visible
                        && d.edge.is_none()
                        && d.update.is_none()
                        && d.watchdog.is_none()
                        && d.service.is_none()
                {
                    return None;
                }
                #[cfg(test)]
                super::p8_idle_controls::work(15 + 12 * _i + 6 * j);
                d.due(now)
            })
            .min()
    }
    pub fn listens(&self, j: usize) -> bool {
        self.dirs[j].div.is_some_and(|c| {
            c.source == 0 || self.dirs[j].run && (j == 0 || self.dirs[j].applied.slave())
        })
    }
    pub fn external_clock(&self) -> bool {
        self.dirs
            .iter()
            .any(|d| d.div.is_some_and(|c| c.source == 0))
    }
    pub fn listening(&self) -> bool {
        self.dirs.iter().enumerate().any(|(j, d)| {
            d.div
                .is_some_and(|c| c.source == 0 || d.run && (j == 0 || d.applied.slave()))
        })
    }
    pub fn outputs(&self, i: usize, s: &mut Signals) {
        let [rb, rw, tb, tw, sd] = LINES[i];
        for (j, b, w) in [(0, rb, rw), (1, tb, tw)] {
            let d = &self.dirs[j];
            let oe = !d.applied.slave();
            s.set(b, d.bck, oe);
            s.set(w, d.ws, oe);
        }
        s.set(sd, self.dirs[1].sd, true);
        s.set(MCLK[i], self.dirs.iter().any(|d| d.mclk), true);
        if i == 0 {
            s.set(128, false, true);
        }
    }
    pub fn event(&mut self, _i: usize, now: u64, apb: u64) {
        let timeout = self.timeout(apb);
        for (j, d) in self.dirs.iter_mut().enumerate() {
            if d.div.is_none() {
                continue;
            }
            if !d.visible && d.update.is_none() && d.edge.is_none() && d.watchdog != Some(now) {
                continue;
            }
            #[cfg(test)]
            super::p8_idle_controls::work(15 + 12 * _i + 6 * j + 1);
            let h = d.half(now);
            d.mclk = d.visible && h & 1 != 0;
            if d.update.is_some_and(|k| k <= h) {
                d.update = None;
                d.applied = d.pending.take().unwrap();
                d.ws = !d.applied.polarity();
            }
            if d.edge.is_some_and(|k| k <= h) {
                d.edge = d.edge.map(|k| k + d.applied.k());
                #[cfg(test)]
                super::p8_idle_controls::work(15 + 12 * _i + 6 * j + 2);
                d.bck = !d.bck;
                if !d.bck {
                    d.ws = (d.pos < d.applied.pulse()) == d.applied.polarity();
                    if j == 1 && d.launch() {
                        self.raw |= 2;
                    }
                } else if j == 1 {
                    d.sample_launched_bit();
                    if d.stopping {
                        // This rising edge is still a data sample for every peer.
                        let (sd, ws) = (d.sd, d.ws);
                        d.stop();
                        d.sd = sd;
                        d.ws = ws;
                        self.raw |= 2;
                    }
                }
                if d.run && !d.starved {
                    d.watchdog = timeout.map(|q| now + q);
                    d.expired = false;
                }
            }
            if d.watchdog == Some(now) {
                self.raw |= 4 << j;
                d.expired = true;
                d.watchdog = None;
            }
        }
    }
    pub fn external(&mut self, i: usize, level: Option<bool>, now: u64, apb: u64) -> bool {
        let mut change = false;
        for d in &mut self.dirs {
            if d.div.is_some_and(|c| c.source == 0) {
                if matches!((d.ext,level),(Some(a),Some(b)) if a!=b) {
                    d.elapsed += 1;
                    change = true;
                }
                d.ext = level;
            }
        }
        if change {
            self.event(i, now, apb);
        }
        change
    }
    pub fn rebind(&mut self, i: usize, sig: u8) {
        if sig == MCLK[i] {
            for d in &mut self.dirs {
                d.ext = None;
            }
            return;
        }
        for j in 0..2 {
            let k = if self.regs[9] & (1 << 27) != 0 {
                0
            } else {
                j * 2
            };
            let d = &mut self.dirs[j];
            if d.applied.slave() && LINES[i][k..k + 2].contains(&sig) {
                d.final_bit_on_sd = false;
                d.last_sample = None;
                d.synced = false;
                d.last_bck = None;
                d.last_ws = None;
            }
        }
    }
    pub fn clocks(&self, j: usize, pins: [Option<bool>; 5]) -> [Option<bool>; 2] {
        let d = &self.dirs[j];
        if !d.applied.slave() {
            return [Some(d.bck), Some(d.ws)];
        }
        let shared = self.regs[9] & (1 << 27) != 0;
        if shared && j == 0 && !self.dirs[1].applied.slave() {
            return [Some(self.dirs[1].bck), Some(self.dirs[1].ws)];
        }
        let k = if shared { 0 } else { 2 * j };
        [pins[k], pins[k + 1]]
    }
    pub fn sample(
        &mut self,
        j: usize,
        pins: [Option<bool>; 5],
        now: u64,
        apb: u64,
    ) -> Result<(), &'static str> {
        let timeout = self.timeout(apb);
        let [b, w] = self.clocks(j, pins);
        let d = &mut self.dirs[j];
        if d.div.is_none() || !d.run || j == 1 && !d.applied.slave() {
            return Ok(());
        }
        let prev = std::mem::replace(&mut d.last_bck, b);
        if b.is_none() {
            d.final_bit_on_sd = false;
            d.synced = false;
            d.last_sample = None;
            d.last_ws = None;
            return Ok(());
        }
        if !d.synced && w == Some(!d.applied.polarity()) {
            d.last_ws = w;
        }
        if j == 1 && prev == Some(false) && b == Some(true) {
            d.sample_launched_bit();
        }
        if prev != Some(j == 1) || b != Some(j == 0) {
            return Ok(());
        }
        if d.applied.slave() {
            let div = d.div.unwrap();
            let time = if div.source == 0 { d.elapsed } else { now };
            if let Some(t) = d.last_sample.replace(time) {
                if u128::from(time - t) < div.minimum_slave_period() {
                    return Err("I2S slave BCK exceeds local service clock / 8");
                }
            }
        }
        if !d.applied.slave() {
            d.synced = true;
        } else if !d.align(w) {
            return Ok(());
        }
        if j == 1 {
            d.launch();
        } else {
            let sd = pins[4].ok_or("unresolved I2S receive data at sampling edge")?;
            self.raw |= d.latch(sd);
        }
        if d.run && !d.starved {
            d.watchdog = timeout.map(|q| now + q);
            d.expired = false;
        }
        Ok(())
    }
    pub fn valid_service(&self, i: usize, dma: &Gdma, enabled: bool, now: u64) -> bool {
        self.dirs.iter().enumerate().all(|(j, d)| {
            let ready = enabled
                && d.div.is_some()
                && (if j == 1 {
                    d.fifo.len() < CAP
                } else {
                    !d.fifo.is_empty()
                })
                && dma.available(i + 3, j == 1) == Availability::Ready;
            if ready {
                d.credit > now && d.service == Some(d.credit)
            } else {
                d.service.is_none()
            }
        })
    }
    pub fn cancel_credit(&mut self) {
        for d in &mut self.dirs {
            d.service = None;
        }
    }
    pub fn settled(&self, pins: [Option<bool>; 5]) -> bool {
        self.dirs.iter().enumerate().all(|(j, d)| {
            !d.run
                || d.div.is_none()
                || j == 1 && !d.applied.slave()
                || d.last_bck == self.clocks(j, pins)[0]
        })
    }
    #[cfg(test)]
    pub fn corrupt(&mut self, k: usize) {
        match k {
            0 => self.regs[16] = 1,
            1 => self.raw = 16,
            2 => self.dirs[0].pos = 999,
            3 => self.dirs[0].fifo.push_back(Octet {
                data: 0,
                index: 3,
                period: 4,
                eof: true,
            }),
            4 => {
                self.dirs[1].pending = Some(Format {
                    timing: u32::MAX,
                    ..Default::default()
                })
            }
            5 => self.dirs[0].visible = true,
            6 => self.dirs[1].edge = Some(1),
            7 => self.dirs[0].service = Some(9),
            8 => self.dirs[1].final_bit_on_sd = true,
            9 => self.dirs[0].partial = 1 << 31,
            10 => self.dirs[1].expired = true,
            _ => self.dirs[0].apb = u64::MAX,
        }
    }
    pub fn service(&mut self, i: usize, dma: &mut Gdma, on: bool, now: u64) {
        for (j, d) in self.dirs.iter_mut().enumerate() {
            let tx = j == 1;
            let req = i + 3;
            d.service = None;
            if d.div.is_none() || !on {
                continue;
            }
            let capacity = |d: &Direction| {
                if tx {
                    d.fifo.len() < CAP
                } else {
                    !d.fifo.is_empty()
                }
            };
            let mut count = 0;
            while capacity(d) && dma.available(req, tx) == Availability::Ready {
                if count == 4 || d.credit > now {
                    d.service = Some(if count == 4 { now + 6 } else { d.credit });
                    break;
                }
                if tx {
                    d.fifo.push_back(Octet::tx(dma.transmit(req)));
                } else {
                    let byte = d.fifo.pop_front().unwrap();
                    dma.receive(req, byte.data, byte.eof);
                }
                count += 1;
            }
            if count != 0 {
                #[cfg(test)]
                super::p8_idle_controls::work(15 + 12 * i + 6 * j + 4);
                d.credit = now + 6;
            }
            d.prime(tx, now);
        }
    }
    pub fn valid(
        &self,
        i: usize,
        now: u64,
        on: bool,
        reset: bool,
        pll: u64,
        exposed: bool,
    ) -> bool {
        if reset {
            return *self == Self::new(i);
        }
        self.raw < 16
            && self.regs.iter().enumerate().all(|(j, &v)| {
                let off = j as u32 * 4;
                match reg(i, off) {
                    None => v == 0,
                    Some((r, _)) if matches!(off, 12 | 16 | 24 | 0x6c) => v == r,
                    Some((_, mask)) => {
                        v & !mask == 0 && (!matches!(off, 0x20 | 0x24) || v & 0x107 == 0)
                    }
                }
            })
            && self.dirs.iter().enumerate().all(|(j, d)| {
                let active =
                    on && self.regs[13] & (1 << 29) != 0 && self.regs[12 + j] & (1 << 26) != 0;
                let div = active
                    .then(|| Divider::decode(self.regs[12 + j], self.regs[14 + j], pll).ok())
                    .flatten();
                let visible =
                    div.is_some() && exposed && j == usize::from(self.regs[12] & (1 << 29) == 0);
                let valid_format = |f: Format| {
                    f.conf & (!reg(i, 0x20 + j as u32 * 4).unwrap().1 | 0x107) == 0
                        && f.conf1 & !reg(i, 0x28 + j as u32 * 4).unwrap().1 == 0
                        && f.tdm & !reg(i, 0x50 + j as u32 * 4).unwrap().1 == 0
                        && f.timing & !reg(i, 0x58 + j as u32 * 4).unwrap().1 == 0
                        && f.threshold <= 4095
                };
                d.epoch <= now
                    && d.elapsed.checked_add(now - d.epoch).is_some()
                    && (d.apb == 0
                        || d.apb == 6
                        || ((12..=12288).contains(&d.apb) && d.apb.is_multiple_of(12)))
                    && (d.div.is_none() || d.apb != 0)
                    && (!d.expired || d.run && self.timeout(d.apb).is_some())
                    && d.watchdog.is_none_or(|q| {
                        let base = if d.div.is_some() { now } else { 0 };
                        self.timeout(d.apb)
                            .is_some_and(|t| q > base && q - base <= t)
                    })
                    && (d.run
                        || d.pos == 0
                            && !d.history
                            && !d.synced
                            && !d.starved
                            && d.partial == 0
                            && !d.final_bit_on_sd)
                    && (!d.final_bit_on_sd || j == 1 && d.run && d.have_frame)
                    && (d.partial == 0
                        || j == 0 && 32 - d.partial.leading_zeros() < d.applied.width())
                    && (d.ext.is_none() || d.div.is_some_and(|c| c.source == 0))
                    && valid_format(d.applied)
                    && d.pending.is_none_or(valid_format)
                    && d.last_sample.is_none_or(|t| {
                        d.run
                            && t <= if div.is_some_and(|c| c.source == 0) {
                                d.elapsed
                            } else {
                                now
                            }
                    })
                    && d.credit <= now.saturating_add(6)
                    && d.service.is_none_or(|q| q == d.credit)
                    && (!d.stopping || j == 1 && d.have_frame && d.run)
                    && d.frozen.is_none_or(Divider::valid)
                    && (d.div.is_none() || d.frozen.is_none())
                    && d.div == div
                    && (d.div.is_none() || {
                        let h = d.half(now);
                        d.edge.is_none_or(|k| k > h && k - h <= d.applied.k())
                            && d.update.is_none_or(|k| k == h + 1)
                    })
                    && (j == 1 || (!d.have_frame && !d.stopping && !d.tail))
                    && (!d.have_frame
                        || d.run
                            && d.frame
                                .iter()
                                .take(d.applied.slots() as usize)
                                .all(|v| v & !(u32::MAX >> (32 - d.applied.width())) == 0))
                    && d.visible == visible
                    && d.mclk == (visible && d.half(now) & 1 != 0)
                    && d.fifo.len() <= CAP
                    && d.pos < d.applied.frame()
                    && d.applied.conf & !reg(i, 0x20 + j as u32 * 4).unwrap().1 == 0
                    && (!d.run || self.validate_start(j).is_ok())
                    && d.fifo.iter().all(|b| {
                        if j == 0 {
                            b.index > 0
                                && b.index <= b.period
                                && b.period <= 4095
                                && b.eof == (b.index == b.period)
                        } else {
                            *b == Octet::tx(b.data)
                        }
                    })
                    && (d.bytes == 0 || d.bytes < d.applied.threshold)
                    && (d.edge.is_none() || d.run && !d.applied.slave())
                    && (d.update.is_none() || d.pending.is_some())
                    && (d.div.is_none() || d.pending.is_some() == d.update.is_some())
                    && (!d.expired || d.watchdog.is_none())
                    && (d.run || d.watchdog.is_none())
                    && d.service.is_none_or(|q| q > now)
                    && d.div.is_none_or(|_| {
                        d.watchdog.is_none_or(|q| q > now)
                            && d.edge.into_iter().chain(d.update).all(|h| h > d.half(now))
                    })
            })
    }
}
