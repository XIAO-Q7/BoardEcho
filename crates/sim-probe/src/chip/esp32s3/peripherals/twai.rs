//! ESP32-S3 TWAI. Protocol progress comes exclusively from decisions on RXD;
//! a transmit request owns staging memory but does not confer ownership of the bus.
mod fifo;
pub(crate) mod wire;
use fifo::Fifo;
use wire::{Frame, Wire};
pub(in crate::chip::esp32s3) const BASE: u64 = 0x6002_b000;
const EVENTS: u16 = 0x1ee;
#[derive(Clone, Copy, Debug, PartialEq, Default)]
enum Link {
    #[default]
    Reset,
    Join(u8),
    Idle,
    Frame,
    Flag {
        passive: bool,
        overload: bool,
        count: u8,
        last: Option<bool>,
        ack_exception: bool,
    },
    Delimiter {
        high: u8,
        dominant: u8,
        passive: bool,
    },
    Intermission(u8),
    Suspend(u8),
    Recovery {
        groups: u8,
        run: u8,
    },
}
// tap indices 0,1,2 correspond to sample-Tq, sample-Tq/2 and sample.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Event {
    Start,
    Tap(u8),
    End,
}
#[derive(Clone, Copy, Debug, PartialEq)]
struct Cell {
    elapsed: u64,
    sample: u64,
    end: u64,
    event: Event,
    sync: bool,
    votes: [Option<bool>; 2],
}
#[derive(Clone, Copy, PartialEq, Debug)]
struct Request {
    frame: Frame,
    single: bool,
    echo: bool,
}
#[derive(Clone, PartialEq, Debug)]
pub(in crate::chip::esp32s3) struct Twai {
    mode: u8,
    ena: u16,
    edges: u16,
    timing0: u16,
    timing1: u8,
    divider: u16,
    warning: u8,
    rec: u8,
    tec: u8,
    off: bool,
    complete: bool,
    alc: (u8, bool),
    ecc: (u8, bool),
    filters: [u8; 8],
    stage: [u8; 13],
    fifo: Fifo,
    request: Option<Request>,
    wire: Wire,
    link: Link,
    cell: Option<Cell>,
    epoch: u64,
    rx: Option<bool>,
    sampled: Option<bool>,
    transmitting: bool,
    fault_tx: bool,
    txd: bool,
    clk_epoch: u64,
    clk_high: bool,
    clk_route: bool,
}
impl Default for Twai {
    fn default() -> Self {
        Self {
            mode: 1,
            ena: 0,
            edges: 0,
            timing0: 0,
            timing1: 0,
            divider: 0,
            warning: 96,
            rec: 0,
            tec: 0,
            off: false,
            complete: true,
            alc: (0, false),
            ecc: (0, false),
            filters: [0; 8],
            stage: [0; 13],
            fifo: Fifo::default(),
            request: None,
            wire: Wire::default(),
            link: Link::Reset,
            cell: None,
            epoch: 0,
            rx: Some(true),
            sampled: Some(true),
            transmitting: false,
            fault_tx: false,
            txd: true,
            clk_epoch: 0,
            clk_high: true,
            clk_route: false,
        }
    }
}
impl Twai {
    #[inline]
    pub(in crate::chip::esp32s3) fn external_wire(&self) -> bool {
        #[allow(unreachable_code)]
        false
    }
    pub(in crate::chip::esp32s3) fn reset_peripheral(&mut self) {
        *self = Self::default();
    }
    fn event(&mut self, bits: u16) {
        self.edges |= bits & self.ena & EVENTS
    }
    fn raw(&self) -> u16 {
        self.edges | (self.ena & u16::from(self.fifo.count != 0))
    }
    pub fn irq(&self) -> bool {
        self.raw() & self.ena != 0
    }
    fn es(&self) -> bool {
        self.tec >= self.warning || self.rec >= self.warning
    }
    fn passive(&self) -> bool {
        self.tec >= 128 || self.rec >= 128
    }
    fn confinement(&self) -> (bool, bool, bool) {
        (self.es(), self.off, self.passive())
    }
    fn changed(&mut self, old: (bool, bool, bool)) {
        if old.0 != self.es() || old.1 != self.off {
            self.event(4)
        }
        if !old.1 && !self.off && old.2 != self.passive() {
            self.event(32)
        }
    }
    fn active(&self) -> bool {
        matches!(
            self.link,
            Link::Frame | Link::Flag { .. } | Link::Delimiter { .. }
        )
    }
    fn activity(&mut self, old: bool) {
        if old != self.active() {
            self.event(256)
        }
    }
    pub fn peek(&self, off: u32) -> Option<u32> {
        Some(match off {
            0 => self.mode.into(),
            4 => 0,
            8 => {
                u32::from(self.fifo.count != 0)
                    | u32::from(self.fifo.dos) << 1
                    | u32::from(self.request.is_none()) << 2
                    | u32::from(self.complete) << 3
                    | u32::from(self.active() && !self.transmitting_role()) << 4
                    | u32::from(self.active() && self.transmitting_role()) << 5
                    | u32::from(self.es()) << 6
                    | u32::from(self.off) << 7
                    | u32::from(self.fifo.miss()) << 8
            }
            12 => self.raw().into(),
            16 => self.ena.into(),
            24 => self.timing0.into(),
            28 => self.timing1.into(),
            44 => self.alc.0.into(),
            48 => self.ecc.0.into(),
            52 => self.warning.into(),
            56 => self.rec.into(),
            60 => self.tec.into(),
            0x40..=0x70 if off.is_multiple_of(4) => {
                let i = ((off - 64) / 4) as usize;
                u32::from(if self.mode & 1 != 0 {
                    *self.filters.get(i).unwrap_or(&0)
                } else {
                    self.fifo.byte(i)
                })
            }
            0x74 => self.fifo.count.into(),
            0x7c => self.divider.into(),
            _ => return None,
        })
    }
    fn transmitting_role(&self) -> bool {
        if self.link == Link::Frame {
            self.transmitting
        } else {
            self.fault_tx
        }
    }
    pub fn read(&mut self, off: u32) -> Option<u32> {
        let v = self.peek(off)?;
        match off {
            12 => self.edges = 0,
            44 => self.alc.1 = false,
            48 => self.ecc.1 = false,
            _ => (),
        }
        Some(v)
    }
    pub fn write(&mut self, off: u32, v: u32, now: u64, a: u64) -> bool {
        let rm = self.mode & 1 != 0;
        let old = self.confinement();
        match off {
            0 => {
                self.mode = if rm {
                    v as u8 & 15
                } else {
                    (self.mode & 14) | (v as u8 & 1)
                };
                if !rm && self.mode & 1 != 0 {
                    self.stop();
                    self.fifo = Fifo::default();
                } else if rm && self.mode & 1 == 0 {
                    self.link = if self.off {
                        self.tec = 127;
                        Link::Recovery { groups: 0, run: 0 }
                    } else {
                        Link::Join(0)
                    };
                    self.begin_cell(now, a);
                }
            }
            4 if !rm && !self.off => {
                if v & 4 != 0 {
                    self.fifo.pop()
                }
                if v & 8 != 0 {
                    self.fifo.dos = false
                }
                if v & 17 != 0 {
                    if self.request.is_none() && self.mode & 2 == 0 {
                        self.request = Some(Request {
                            frame: Frame::from_stage(&self.stage),
                            single: v & 2 != 0,
                            echo: v & 16 != 0,
                        });

                        self.complete = false;
                        self.arm(now, a);
                    }
                } else if v & 2 != 0 && !self.transmitting && self.request.take().is_some() {
                    self.complete = true;
                    self.event(2);
                    if self.link == Link::Idle {
                        self.cell = None
                    }
                }
            }
            16 => self.ena = v as u16 & (EVENTS | 1),
            24 if rm => self.timing0 = v as u16 & 0xdfff,
            28 if rm => self.timing1 = v as u8,
            52 if rm => self.warning = v as u8,
            56 if rm && !self.off => self.rec = v as u8,
            60 if rm && !self.off => self.tec = v as u8,
            0x40..=0x70 if off.is_multiple_of(4) => {
                let i = ((off - 64) / 4) as usize;
                if rm {
                    if let Some(b) = self.filters.get_mut(i) {
                        *b = v as u8
                    }
                } else if self.request.is_none() {
                    self.stage[i] = v as u8
                }
            }
            0x7c => {
                let next =
                    v as u16 & if rm { 511 } else { 255 } | if rm { 0 } else { self.divider & 256 };
                if next != self.divider {
                    self.clk_epoch = now;
                    self.clk_high = true;
                    self.divider = next
                }
            }
            4 | 8 | 12 | 24 | 28 | 44 | 48 | 52 | 56 | 60 | 0x74 => (),
            _ => return false,
        }
        self.changed(old);
        true
    }
    fn stop(&mut self) {
        let active = self.active();
        self.link = Link::Reset;
        self.cell = None;
        self.request = None;
        self.transmitting = false;
        self.txd = true;
        self.fault_tx = false;
        self.wire = Wire::default();
        self.activity(active)
    }
    fn tq(&self, a: u64) -> u64 {
        a * 2 * (1 + u64::from(self.timing0 & 8191))
    }
    fn timing(&self, a: u64) -> (u64, u64) {
        let tq = self.tq(a);
        let sample = tq * (2 + u64::from(self.timing1 & 15));
        (sample, sample + tq * (1 + u64::from(self.timing1 >> 4 & 7)))
    }
    fn begin_cell(&mut self, now: u64, a: u64) {
        let (sample, end) = self.timing(a);
        self.epoch = now;
        self.cell = Some(Cell {
            elapsed: 0,
            sample,
            end,
            event: Event::Tap(if self.timing1 & 128 != 0 { 0 } else { 2 }),
            sync: false,
            votes: [None; 2],
        });
        self.txd = match self.link {
            Link::Frame if self.transmitting => self.wire.tx(self.request.unwrap().frame),
            Link::Frame => !(self.wire.trailer == 2 && self.wire.crc_ok() && self.mode & 2 == 0),
            Link::Flag { passive, .. } => passive || self.mode & 2 != 0,
            _ => true,
        };
    }
    fn arm(&mut self, now: u64, a: u64) {
        if self.link != Link::Idle || self.request.is_none() || self.rx != Some(true) {
            return;
        }
        let (_, b) = self.timing(a);
        let delay = (b - (now - self.epoch) % b) % b;
        self.cell = Some(Cell {
            elapsed: 0,
            sample: 0,
            end: delay,
            event: Event::Start,
            sync: false,
            votes: [None; 2],
        });
    }
    pub fn listening(&self) -> bool {
        self.mode & 1 == 0
    }
    pub fn ticking(&self) -> bool {
        self.cell.is_some() || self.clk_route && self.divider & 256 == 0
    }
    fn half(&self, a: u64) -> u64 {
        if self.divider & 255 == 255 {
            a / 2
        } else {
            a * (u64::from(self.divider & 255) + 1)
        }
    }
    pub fn route(&mut self, on: bool, now: u64, a: u64) {
        self.clk_route = on;
        self.clk_high = !on
            || self.divider & 256 != 0
            || ((now - self.clk_epoch) / self.half(a)).is_multiple_of(2);
    }
    pub fn gate_on(&mut self, now: u64) {
        self.epoch = now;
        self.clk_epoch = now;
        self.clk_high = true;
    }
    pub fn outputs(&self) -> (bool, bool, bool) {
        (self.txd, !self.off, self.clk_high)
    }
    pub fn epoch_change(&mut self, old: u64, new: u64, now: u64) {
        let scale = |v: u64| (v * new).div_ceil(old);
        if let Some(c) = &mut self.cell {
            c.elapsed = scale(c.elapsed);
            c.sample = scale(c.sample);
            c.end = scale(c.end)
        }
        self.epoch = now;
        self.clk_epoch = now;
        self.clk_high = true;
    }
    fn target(c: Cell, tq: u64) -> u64 {
        match c.event {
            Event::Tap(i) => c.sample - (2 - u64::from(i)) * tq / 2,
            _ => c.end,
        }
    }
    pub fn distance(&self, now: u64, a: u64) -> Option<u64> {
        #[cfg(test)]
        super::p8_idle_controls::work(4);
        let clk = (self.clk_route && self.divider & 256 == 0).then(|| {
            let h = self.half(a);
            h - (now - self.clk_epoch) % h
        });
        self.cell
            .map(|c| Self::target(c, self.tq(a)).saturating_sub(c.elapsed))
            .into_iter()
            .chain(clk)
            .min()
    }
    pub fn elapse(&mut self, q: u64) {
        if let Some(c) = &mut self.cell {
            c.elapsed += q
        }
    }
    fn start_frame(&mut self, tx: bool, now: u64, a: u64) {
        let active = self.active();
        self.link = Link::Frame;
        self.wire = Wire::default();
        self.transmitting = tx;
        self.fault_tx = false;
        self.begin_cell(now, a);
        self.activity(active)
    }
    pub fn input(&mut self, new: Option<bool>, now: u64, a: u64) {
        #[cfg(test)]
        super::p8_idle_controls::work(5);
        let old = std::mem::replace(&mut self.rx, new);
        if old == new {
            return;
        }

        if self.link == Link::Idle || matches!(self.link, Link::Suspend(_)) {
            if old == Some(true) && new == Some(false) {
                let tx = self.link == Link::Idle
                    && self
                        .cell
                        .is_some_and(|c| c.event == Event::Start && c.elapsed == c.end);
                self.start_frame(tx, now, a);
            } else if self.link == Link::Idle {
                self.cell = None;
                self.arm(now, a);
            }
        } else if matches!(self.link, Link::Recovery { .. } | Link::Join(_))
            && self.cell.is_none()
            && new == Some(true)
        {
            self.begin_cell(now, a)
        } else if self.link == Link::Frame
            && old == Some(true)
            && new == Some(false)
            && self.sampled == Some(true)
        {
            let tq = self.tq(a);
            let sjw = tq * (1 + u64::from(self.timing0 >> 14));
            if let Some(c) = &mut self.cell {
                if c.elapsed != 0 && !c.sync && c.elapsed < c.end {
                    let d = if c.event == Event::End {
                        c.end - c.elapsed
                    } else {
                        c.elapsed
                    };
                    let correction = d.div_ceil(tq).min(sjw / tq) * tq;
                    if matches!(c.event, Event::Tap(0))
                        || c.event == Event::Tap(2) && self.timing1 & 128 == 0
                    {
                        c.sample += correction;
                        c.end += correction;
                    } else if c.event == Event::End {
                        c.end = c.end.saturating_sub(correction).max(c.elapsed)
                    }
                    c.sync = true;
                }
            }
        }
    }
    // Boundary drives precede pad settlement. Tap decisions follow it.
    pub fn drive(&mut self, now: u64, a: u64) {
        #[cfg(test)]
        super::p8_idle_controls::work(6);
        if self.clk_route {
            self.route(true, now, a)
        }
        let Some(c) = self.cell else { return };
        if c.elapsed < c.end {
            return;
        }
        match c.event {
            Event::Start => self.start_frame(true, now, a),
            Event::End => match self.link {
                Link::Idle => {
                    self.txd = true;
                    self.cell = None;
                    self.epoch = now;
                    if self.request.is_some() && self.rx == Some(true) {
                        self.start_frame(true, now, a)
                    }
                }
                Link::Recovery { run: 0, .. } | Link::Join(0) if self.rx != Some(true) => {
                    self.cell = None;
                    self.txd = true
                }
                _ => self.begin_cell(now, a),
            },
            _ => (),
        }
    }
    pub fn sample(&mut self, a: u64) {
        let tq = self.tq(a);
        let Some(c) = &mut self.cell else { return };
        let Event::Tap(i) = c.event else { return };
        if c.elapsed < Self::target(*c, tq) {
            return;
        }
        if i < 2 {
            c.votes[usize::from(i)] = self.rx;
            c.event = Event::Tap(i + 1);
            return;
        }
        let bit = if self.timing1 & 128 == 0 {
            self.rx
        } else {
            let b = [c.votes[0], c.votes[1], self.rx];
            [false, true]
                .into_iter()
                .find(|&v| b.iter().filter(|&&b| b == Some(v)).count() >= 2)
        };
        c.event = Event::End;
        self.sampled = bit;
        let old = self.confinement();
        let active = self.active();
        self.decision(bit);
        self.activity(active);
        self.changed(old)
    }
    fn charge(&mut self, tx: bool, n: u8) {
        if self.mode & 2 != 0 {
            return;
        }
        if !tx {
            if self.rec < 128 {
                self.rec = self.rec.saturating_add(n).min(128)
            }
        } else if let Some(t) = self.tec.checked_add(n) {
            self.tec = t
        } else {
            self.off = true;
            self.mode |= 1;
            self.tec = 127;
            self.rec = 0;
            self.stop()
        }
    }
    fn terminal(&mut self) {
        if self.request.is_some_and(|r| r.single) {
            self.request = None;
            self.event(2)
        }
    }
    fn fault(&mut self, kind: u8, segment: u8) {
        let tx = self.transmitting;
        self.fault_tx = tx;
        if !self.ecc.1 {
            self.ecc = (kind | u8::from(!tx) << 5 | segment, true)
        }
        self.event(128);
        let passive = self.passive() || self.mode & 2 != 0;
        let ack_exception = tx && passive && segment == 25 && kind == 192;
        let arb_stuff = tx
            && self.wire.stuff
            && self.txd
            && self.wire.pos <= if self.wire.frame.ext { 32 } else { 13 }
            && self.sampled == Some(false);
        if tx {
            self.terminal()
        }
        self.transmitting = false;
        self.wire = Wire::default();
        self.link = Link::Flag {
            passive,
            overload: false,
            count: 0,
            last: None,
            ack_exception,
        };
        if !ack_exception && !arb_stuff {
            self.charge(tx, if tx { 8 } else { 1 })
        }
    }
    fn finish(&mut self, overload: bool) {
        let tx = self.transmitting;
        let frame = self.wire.frame;
        let deliver = !tx || self.request.is_some_and(|r| r.echo);
        if tx {
            self.tec = self.tec.saturating_sub(1);
            self.complete = true;
            self.event(2);
            self.request = None;
        } else if self.mode & 2 == 0 {
            self.rec = self.rec.saturating_sub(1).min(127)
        }
        if deliver && frame.accepts(&self.filters, self.mode & 8 != 0) && self.fifo.push(frame) {
            self.event(8)
        }
        self.wire = Wire::default();
        self.transmitting = false;
        self.fault_tx = tx;
        self.link = Link::Intermission(0);
        if overload {
            self.overload()
        }
    }
    fn overload(&mut self) {
        self.link = Link::Flag {
            passive: false,
            overload: true,
            count: 0,
            last: None,
            ack_exception: false,
        };
    }
    fn decision(&mut self, bit: Option<bool>) {
        let hi = bit == Some(true);
        match self.link {
            Link::Reset | Link::Idle => (),
            Link::Join(n) => {
                self.link = if hi && n == 10 {
                    Link::Idle
                } else {
                    Link::Join(if hi { n + 1 } else { 0 })
                }
            }
            Link::Recovery { groups, run } => {
                if hi && run == 10 {
                    self.tec = 126u8.saturating_sub(groups);
                    self.link = if groups == 127 {
                        self.off = false;
                        self.rec = 0;
                        Link::Idle
                    } else {
                        Link::Recovery {
                            groups: groups + 1,
                            run: 0,
                        }
                    };
                } else {
                    self.link = Link::Recovery {
                        groups,
                        run: if hi { run + 1 } else { 0 },
                    }
                }
            }
            Link::Frame => {
                let seg = self.wire.segment();
                let Some(b) = bit else {
                    self.fault(0, seg);
                    return;
                };
                if self.transmitting && b != self.txd && self.wire.trailer != 2 {
                    if self.txd && !b && self.wire.alc().is_some() {
                        if !self.alc.1 {
                            self.alc = (self.wire.alc().unwrap(), true)
                        }
                        self.event(64);
                        self.terminal();
                        self.transmitting = false;
                    } else {
                        self.fault(if self.wire.stuff { 128 } else { 0 }, seg);
                        return;
                    }
                }
                match self.wire.trailer {
                    0 => {
                        if let Err(kind) = self.wire.receive(b) {
                            self.fault(kind, seg)
                        }
                    }
                    2 if !self.transmitting && !self.txd && b => self.fault(0, 25),
                    2 if self.transmitting && b && self.mode & 4 == 0 => self.fault(192, 25),
                    3 if !self.wire.crc_ok() => self.fault(192, 27),
                    10 => self.finish(!b),
                    2 => self.wire.trailer += 1,
                    _ if !b => self.fault(64, seg),
                    _ => self.wire.trailer += 1,
                }
            }
            Link::Flag {
                passive,
                overload,
                count,
                last,
                mut ack_exception,
            } => {
                if ack_exception && bit == Some(false) {
                    self.charge(true, 8);
                    ack_exception = false;
                }
                if !passive && hi && self.mode & 2 == 0 {
                    self.charge(self.fault_tx, 8)
                }
                if self.off {
                    return;
                }
                let count = if bit.is_none() || !passive && !overload && hi && self.mode & 2 == 0 {
                    0
                } else if passive && last != bit {
                    1
                } else {
                    count + 1
                };
                self.link = if count == 6 {
                    Link::Delimiter {
                        high: 0,
                        dominant: 0,
                        passive,
                    }
                } else {
                    Link::Flag {
                        passive,
                        overload,
                        count,
                        last: bit,
                        ack_exception,
                    }
                }
            }
            Link::Delimiter {
                high,
                dominant,
                passive,
            } => {
                if hi {
                    self.link = if high == 7 {
                        Link::Intermission(0)
                    } else {
                        Link::Delimiter {
                            high: high + 1,
                            dominant: 0,
                            passive,
                        }
                    }
                } else if high == 7 {
                    self.overload()
                } else {
                    if bit == Some(false)
                        && (dominant % 8 == 7 || dominant == 0 && high == 0 && !self.fault_tx)
                    {
                        self.charge(self.fault_tx, 8)
                    }
                    if !self.off {
                        self.link = Link::Delimiter {
                            high: 0,
                            dominant: if dominant == 15 { 8 } else { dominant + 1 },
                            passive,
                        }
                    }
                }
            }
            Link::Intermission(n) => {
                if !hi && n < 2 {
                    self.overload()
                } else if n == 2 && bit == Some(false) {
                    self.link = Link::Frame;
                    self.transmitting = false;
                    self.wire = Wire::default();
                    self.wire.receive(false).unwrap();
                } else if n == 2 {
                    self.link = if self.fault_tx && self.passive() {
                        Link::Suspend(0)
                    } else {
                        Link::Idle
                    }
                } else {
                    self.link = Link::Intermission(n + 1)
                }
            }
            Link::Suspend(n) => {
                self.link = if n == 7 {
                    Link::Idle
                } else {
                    Link::Suspend(n + 1)
                }
            }
        }
    }
    pub fn settled(&self, clock: bool, route: bool, rx: Option<bool>, now: u64, a: u64) -> bool {
        !clock
            || self.clk_route == route
                && (!self.listening() || self.rx == rx)
                && (!route
                    || self.clk_high
                        == (self.divider & 256 != 0
                            || (now.saturating_sub(self.clk_epoch) / self.half(a))
                                .is_multiple_of(2)))
    }
    #[cfg(test)]
    pub(in crate::chip::esp32s3) fn corrupt(&mut self, n: usize) {
        match n {
            0 => self.edges |= 16,
            1 => {
                self.cell = Some(Cell {
                    elapsed: u64::MAX,
                    end: 0,
                    sample: 0,
                    event: Event::Tap(255),
                    sync: false,
                    votes: [None; 2],
                })
            }
            2 => self.wire.pos = 255,
            3 => self.fifo.corrupt(),
            4 => {
                self.link = Link::Recovery {
                    groups: 128,
                    run: 11,
                }
            }
            5 => self.alc.0 = 32,
            6 => self.ecc = (0xff, true),
            7 => self.transmitting = true,
            8 => {
                self.request = Some(Request {
                    frame: Frame::default(),
                    single: false,
                    echo: false,
                })
            }
            _ => unreachable!(),
        }
    }
    pub fn valid(&self, now: u64, a: u64, reset: bool) -> bool {
        if reset {
            return self == &Self::default();
        }
        let (s, b) = self.timing(a);
        let tq = self.tq(a);
        let sjw = tq * (1 + u64::from(self.timing0 >> 14));
        self.mode <= 15
            && self.ena & !(EVENTS | 1) == 0
            && self.edges & !EVENTS == 0
            && self.timing0 & 0x2000 == 0
            && self.divider <= 511
            && self.alc.0 < 32
            && (self.ecc == (0, false) || matches!(self.ecc.0&31,2..=15|17..=19|22..=28))
            && self.epoch <= now
            && self.clk_epoch <= now
            && self.fifo.valid()
            && self.wire.valid()
            && self.request.is_none_or(|r| {
                self.mode & 3 == 0
                    && !self.off
                    && !self.complete
                    && r.frame == Frame::from_stage(&self.stage)
            })
            && (!self.transmitting
                || self.link == Link::Frame
                    && self.request.is_some_and(|r| self.wire.matches_tx(r.frame)))
            && (self.link == Link::Frame || self.wire == Wire::default())
            && self.cell.is_none_or(|c| match c.event {
                Event::Start => {
                    self.link == Link::Idle
                        && self.request.is_some()
                        && c.end <= b
                        && c.sample == 0
                        && !c.sync
                        && c.votes == [None; 2]
                        && c.elapsed <= c.end
                }
                _ => {
                    c.sample >= s
                        && c.sample <= s + sjw
                        && c.end >= c.sample
                        && c.end <= b + sjw
                        && match c.event {
                            Event::Tap(i) => {
                                i <= 2
                                    && (i == 2 || self.timing1 & 128 != 0)
                                    && (self.timing1 & 128 != 0 || c.votes == [None; 2])
                                    && (i != 0 || c.votes == [None; 2])
                                    && (i != 1
                                        || c.elapsed >= c.sample - tq && c.votes[1].is_none())
                                    && (i != 2
                                        || self.timing1 & 128 == 0
                                        || c.elapsed >= c.sample - tq / 2)
                                    && self.txd
                                        == match self.link {
                                            Link::Frame if self.transmitting => {
                                                self.wire.tx(self.request.unwrap().frame)
                                            }
                                            Link::Frame => {
                                                !(self.wire.trailer == 2
                                                    && self.wire.crc_ok()
                                                    && self.mode & 2 == 0)
                                            }
                                            Link::Flag { passive, .. } => {
                                                passive || self.mode & 2 != 0
                                            }
                                            _ => true,
                                        }
                                    && c.elapsed <= Self::target(c, tq)
                            }
                            _ => c.elapsed >= c.sample && c.elapsed <= c.end,
                        }
                }
            })
            && (self.mode & 1 != 0) == (self.link == Link::Reset)
            && (!self.off
                || matches!(self.link, Link::Reset | Link::Recovery { .. }) && self.rec == 0)
            && match self.link {
                Link::Reset => self.cell.is_none() && self.txd && (!self.off || self.tec <= 127),
                Link::Join(n) => n < 11 && !self.off && (n == 0 || self.cell.is_some()),
                Link::Recovery { groups, run } => {
                    self.off
                        && groups < 128
                        && run < 11
                        && self.tec == 127 - groups
                        && (run == 0 || self.cell.is_some())
                }
                Link::Idle => {
                    !self.off
                        && self.txd
                        && self
                            .cell
                            .is_none_or(|c| matches!(c.event, Event::Start | Event::End))
                }
                Link::Intermission(n) => n < 3 && self.cell.is_some(),
                Link::Suspend(n) => n < 8 && self.cell.is_some(),
                Link::Flag {
                    count,
                    passive,
                    ack_exception,
                    ..
                } => {
                    count < 6 && (!ack_exception || passive && self.fault_tx) && self.cell.is_some()
                }
                Link::Delimiter { high, dominant, .. } => {
                    high < 8 && dominant < 16 && self.cell.is_some()
                }
                Link::Frame => self.cell.is_some() || self.external_wire(),
            }
    }
}
