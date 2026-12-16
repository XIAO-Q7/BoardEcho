//! RMT v1: four transmitters and four receivers share a 384-word symbol RAM.
//! Deadlines are group-clock edges. Only the group divider converts them to
//! fabric quanta; symbol loads, APB copies and IRQ sampling do not advance time.
use super::pads::Signals;
pub(in crate::chip::esp32s3) const BASE: u64 = 0x60016000;
const WORDS: usize = 384;
const MASK: u32 = 0x3fff_ffff;
const fn bit(v: u32, n: u8) -> bool {
    v & (1 << n) != 0
}
#[derive(Clone, PartialEq, Default)]
struct Channel {
    conf: u32,
    conf1: u32,
    live: u32,
    live1: u32,
    carrier: u32,
    limit: u32,
    live_limit: u32,
    apb: usize,
    ptr: usize,
    flags: u32,
    retired: u16,
    loops: u16,
    level: bool,
    word: u32,
    second: bool,
    stop: bool,
    // Tick counter origin and pending half expiry, in group edges.
    origin: u64,
    ticks_at_origin: u64,
    expires: Option<u64>,
    input: Option<bool>,
    candidate: Option<(bool, u64)>,
    last: Option<u64>,
    low: Option<u16>,
}
impl Channel {
    fn new(i: usize) -> Self {
        let (conf, conf1, carrier) = if i < 4 {
            (0x710200, 0, 0x400040)
        } else {
            (0x317fff02, 0x1e8, 0)
        };
        Self {
            conf,
            conf1,
            live: conf,
            live1: conf1,
            carrier,
            limit: 128,
            live_limit: 128,
            ptr: if i < 4 { 0 } else { 192 },
            apb: if i < 4 { 0 } else { 192 },
            ..Default::default()
        }
    }
    // Carrier high/low counts are group clock periods, independent of the
    // symbol prescaler. Restart the carrier at the start of a modulated mark.
    fn carrier_output(&self, edge: u64) -> (bool, Option<u64>) {
        let Some(end) = self.expires else {
            return (self.level, None);
        };
        let active = bit(self.live, 22);
        if !bit(self.live, 21) || self.level != active {
            return (self.level, None);
        }
        let high = u64::from(self.carrier >> 16);
        let low = u64::from(self.carrier & 0xffff);
        if high == 0 || low == 0 {
            return (low == 0, None);
        }
        let len = if self.second {
            self.word >> 16
        } else {
            self.word
        } & 0x7fff;
        let elapsed = (u64::from(len) * self.divider(false)).saturating_sub(end - edge);
        let phase = elapsed % (high + low);
        let first = if active { high } else { low };
        if phase < first {
            (active, Some(edge + first - phase))
        } else {
            (!active, Some(edge + high + low - phase))
        }
    }
    fn size(&self, rx: bool) -> usize {
        ((self.conf >> if rx { 24 } else { 16 }) & 15) as usize * 48
    }
    fn divider(&self, rx: bool) -> u64 {
        let c = (self.live >> if rx { 0 } else { 8 }) & 255;
        if c == 0 {
            256
        } else {
            c.into()
        }
    }
    fn tick(&self, edge: u64, rx: bool) -> u64 {
        self.ticks_at_origin + (edge - self.origin) / self.divider(rx)
    }
    // Complete channel ticks survive a divider write. Restart the prescaler at
    // this group edge; in particular never reinterpret an accepted RX timestamp.
    fn rephase(&mut self, edge: u64, rx: bool, new_div: u64) {
        let old_div = self.divider(rx);
        self.ticks_at_origin = self.tick(edge, rx);
        self.origin = edge;
        if let Some(end) = &mut self.expires {
            *end = edge + (*end - edge).div_ceil(old_div) * new_div;
        }
    }
    fn threshold(&mut self) -> bool {
        self.retired += 1;
        let lim = self.live_limit & 511;
        if lim != 0 && u32::from(self.retired) >= lim {
            self.retired = 0;
            true
        } else {
            self.retired %= 512;
            false
        }
    }
}
#[derive(Clone, PartialEq)]
pub(in crate::chip::esp32s3) struct Rmt {
    ch: [Channel; 8],
    ram: Box<[u32; WORDS]>,
    sys: u32,
    sim: u32,
    date: u32,
    raw: u32,
    ena: u32,
    active: u8,
    armed: u8,
    edges: u64,
    rem: u64,
    elapsed: u64,
}
impl Default for Rmt {
    fn default() -> Self {
        Self {
            ch: std::array::from_fn(Channel::new),
            ram: Box::new([0; WORDS]),
            sys: 0x05000010,
            sim: 0,
            date: 0x02101181,
            raw: 0,
            ena: 0,
            active: 0,
            armed: 0,
            edges: 0,
            rem: 0,
            elapsed: 0,
        }
    }
}
impl Rmt {
    fn running(&self, i: usize) -> bool {
        (self.active | self.armed) & (1 << i) != 0
    }
    pub fn listening(&self) -> bool {
        self.active & 0xf0 != 0 && bit(self.sys, 26)
    }
    pub fn irq(&self) -> bool {
        self.raw & self.ena != 0
    }
    pub fn outputs(&self, s: &mut Signals) {
        for i in 0..4 {
            s.set(81 + i as u8, self.ch[i].carrier_output(self.edges).0, true)
        }
    }
    pub(in crate::chip::esp32s3) fn ticking(&self) -> bool {
        bit(self.sys, 26) && self.active != 0
    }
    fn ratio(&self) -> (u64, u64, u64) {
        (
            1 + u64::from(self.sys >> 4 & 255),
            u64::from(self.sys >> 12 & 63),
            u64::from(self.sys >> 18 & 63).max(1),
        )
    }
    fn source(&self, apb: u64) -> u64 {
        if self.sys >> 24 & 3 == 3 {
            12
        } else {
            apb
        }
    }
    fn duration(&self, k: u64, apb: u64) -> u128 {
        let (n, a, b) = self.ratio();
        let k = u128::from(k);
        u128::from(self.source(apb))
            * (k * u128::from(n) + (u128::from(self.rem) + k * u128::from(a)) / u128::from(b))
    }
    fn next(&self) -> Option<u64> {
        if !self.ticking() {
            return None;
        }
        self.ch
            .iter()
            .enumerate()
            .filter(|(i, _)| self.active & (1 << i) != 0)
            .flat_map(|(i, c)| {
                [
                    c.expires,
                    c.candidate.map(|x| x.1),
                    (i < 4).then(|| c.carrier_output(self.edges).1).flatten(),
                ]
            })
            .flatten()
            .min()
    }
    pub fn distance(&self, apb: u64) -> Option<u64> {
        let edge = self.next()?;
        u64::try_from(self.duration(edge - self.edges, apb) - u128::from(self.elapsed)).ok()
    }
    pub fn apb_clock(&self) -> bool {
        self.sys >> 24 & 3 == 1
    }
    pub fn epoch(&mut self) {
        self.elapsed = 0;
        self.rem = 0
    }
    pub fn elapse(&mut self, q: u64, apb: u64) {
        if !self.ticking() {
            return;
        }
        let (n, a, b) = self.ratio();
        let total = u128::from(self.elapsed) + u128::from(q);
        let source_edges = total / u128::from(self.source(apb));
        // Invert floor((k*(n*b+a)+rem)/b) <= source_edges.
        let k = (((source_edges + 1) * u128::from(b) - 1 - u128::from(self.rem))
            / u128::from(n * b + a)) as u64;
        self.elapsed = (total - self.duration(k, apb)) as u64;
        self.rem = ((u128::from(self.rem) + u128::from(k) * u128::from(a)) % u128::from(b)) as u64;
        self.edges += k;
        for i in 0..8 {
            if self.active & (1 << i) == 0 {
                continue;
            }
            if self.ch[i].expires == Some(self.edges) {
                if i < 4 {
                    self.tx_advance(i)
                } else {
                    self.rx_end(i)
                }
            }
            if self.active & (1 << i) != 0
                && self.ch[i].candidate.is_some_and(|x| x.1 == self.edges)
            {
                let (v, _) = self.ch[i].candidate.take().unwrap();
                self.accept(i, v)
            }
        }
    }
    fn span(&self, i: usize) -> std::ops::Range<usize> {
        48 * i..48 * i + self.ch[i].size(i >= 4)
    }
    fn validate_start(&self, i: usize) -> Result<(), &'static str> {
        let span = self.span(i);
        if span.is_empty() || span.end > WORDS {
            return Err("RMT span outside symbol RAM");
        }
        if (0..8).any(|j| {
            j != i
                && self.running(j)
                && self.span(j).start < span.end
                && span.start < self.span(j).end
        }) {
            return Err("overlapping RMT channel spans");
        }
        let c = &self.ch[i];
        if i >= 4 && bit(c.live, 28) || i < 4 && bit(c.live, 21) && !bit(c.live, 20) {
            return Err("unsupported active RMT carrier");
        }
        if i == 3 && bit(c.conf, 25) || i == 7 && bit(c.conf, 23) {
            return Err("unsupported RMT GDMA transport");
        }
        if bit(self.sys, 2) {
            return Err("RMT RAM powered down");
        }
        if !matches!(self.sys >> 24 & 3, 1 | 3) {
            return Err("unsupported RMT clock source");
        }
        let a = self.sys >> 12 & 63;
        let b = self.sys >> 18 & 63;
        if a != 0 && a >= b {
            return Err("invalid fractional RMT divisor");
        }
        Ok(())
    }
    fn halt(&mut self, i: usize) {
        self.active &= !(1 << i);
        self.armed &= !(1 << i);
        let c = &mut self.ch[i];
        c.expires = None;
        c.candidate = None;
        c.last = None;
        c.low = None;
    }
    fn tx_end(&mut self, i: usize, level: bool) {
        self.halt(i);
        let c = &mut self.ch[i];
        c.level = if bit(c.live, 6) {
            bit(c.live, 5)
        } else {
            level
        };
        self.raw |= 1 << i;
    }
    fn tx_half(&mut self, i: usize) {
        let c = &mut self.ch[i];
        let half = if c.second { c.word >> 16 } else { c.word };
        let len = half & 32767;
        let level = bit(half, 15);
        if len != 0 {
            c.level = level;
            c.expires = Some(self.edges + u64::from(len) * c.divider(false));
            return;
        }
        if bit(c.live, 3) {
            let limit = (c.live_limit >> 9) & 1023;
            let done = bit(c.live_limit, 19) && limit > 0 && {
                c.loops += 1;
                u32::from(c.loops) >= limit
            };
            if done {
                c.loops = 0;
                self.raw |= 1 << (12 + i);
            }
            if !done || !bit(c.live_limit, 21) {
                c.ptr = 48 * i;
                c.word = self.ram[c.ptr];
                c.second = false;
                if c.word & 32767 != 0 {
                    self.tx_half(i);
                    return;
                }
                c.flags |= 1 << 25;
                self.raw |= 1 << (4 + i);
                self.halt(i);
                return;
            }
        }
        self.tx_end(i, level)
    }
    fn tx_advance(&mut self, i: usize) {
        let span = self.span(i);
        let c = &mut self.ch[i];
        if c.second {
            if c.threshold() {
                self.raw |= 1 << (8 + i)
            }
            c.ptr += 1;
            if c.ptr >= span.end {
                if bit(c.conf, 4) || bit(c.live, 3) {
                    c.ptr = span.start
                } else {
                    c.flags |= 1 << 25;
                    self.raw |= 1 << (4 + i);
                    self.halt(i);
                    return;
                }
            }
            c.word = self.ram[c.ptr]
        }
        c.second = !c.second;
        self.tx_half(i);
    }
    fn start(&mut self, i: usize) -> Result<(), &'static str> {
        self.validate_start(i)?;
        if i < 4 && bit(self.ch[i].live, 3) && self.ram[i * 48] & 32767 == 0 {
            return Err("zero-time continuous RMT program");
        }
        if self.running(i) {
            return Err("RMT channel already running");
        }
        let mut launch = 1 << i;
        if i < 4 && bit(self.sim, 4) && self.sim & launch != 0 {
            self.ch[i].ptr = i * 48;
            self.armed |= launch as u8;
            launch = self.sim & 15;
            if u32::from(self.armed) & launch != launch {
                return Ok(());
            }
            self.armed &= !(launch as u8);
        }
        self.active |= launch as u8;
        for j in 0..8 {
            if launch & (1 << j) != 0 {
                let c = &mut self.ch[j];
                c.origin = self.edges;
                c.ticks_at_origin = 0;
                c.retired = 0;
                c.ptr = j * 48;
                c.second = false;
                c.low = None;
                c.last = None;
                c.input = None;
                if j < 4 {
                    c.word = self.ram[c.ptr];
                    self.tx_half(j)
                }
            }
        }
        Ok(())
    }
    fn rx_word(&mut self, i: usize, w: u32) -> bool {
        let span = self.span(i);
        let c = &mut self.ch[i];
        if !bit(c.conf1, 3) || !span.contains(&c.ptr) {
            c.flags |= if !bit(c.conf1, 3) { 1 << 25 } else { 1 << 26 };
            self.raw |= 1 << (16 + i);
            self.halt(i);
            return false;
        }
        self.ram[c.ptr] = w;
        c.ptr += 1;
        if c.ptr == span.end && bit(c.conf1, 13) {
            c.ptr = span.start
        }
        if c.threshold() {
            self.raw |= 1 << (20 + i)
        }
        true
    }
    fn rx_end(&mut self, i: usize) {
        let c = &mut self.ch[i];
        let end = u32::from(c.input == Some(true)) << 15;
        let w = c.low.take().map_or(end, |lo| u32::from(lo) | (end << 16));
        if self.rx_word(i, w) {
            self.raw |= 1 << (12 + i);
        }
        self.halt(i);
    }
    fn accept(&mut self, i: usize, v: bool) {
        let c = &mut self.ch[i];
        let div = c.divider(true);
        let tick = c.tick(self.edges, true);
        if let Some(last) = c.last {
            let n = tick - last;
            if n > 0 {
                let half = (n as u16) | (u16::from(c.input == Some(true)) << 15);
                if let Some(lo) = c.low.take() {
                    if !self.rx_word(i, u32::from(lo) | u32::from(half) << 16) {
                        return;
                    }
                } else {
                    c.low = Some(half);
                }
            }
        }
        let c = &mut self.ch[i];
        c.input = Some(v);
        c.last = Some(tick);
        c.expires =
            Some(c.origin + (tick - c.ticks_at_origin + 1 + u64::from(c.live >> 8 & 32767)) * div);
    }
    pub fn inputs(&mut self, v: [Option<bool>; 4]) {
        for (j, pin) in v.into_iter().enumerate() {
            let i = j + 4;
            if self.active & (1 << i) == 0 {
                continue;
            }
            let c = &mut self.ch[i];
            let Some(pin) = pin else {
                c.candidate = None;
                continue;
            };
            if c.input.is_none() {
                c.input = Some(pin);
                continue;
            }
            if c.input == Some(pin) {
                c.candidate = None;
                continue;
            }
            if c.candidate.is_some_and(|x| x.0 == pin) {
                continue;
            }
            let filter = if bit(c.live1, 4) {
                u64::from(c.live1 >> 5 & 255)
            } else {
                0
            };
            let due = self.edges + u64::from(self.elapsed != 0) + filter;
            if due == self.edges {
                self.accept(i, pin)
            } else {
                c.candidate = Some((pin, due))
            }
        }
    }
    fn owner(&self, k: usize) -> usize {
        (0..8)
            .find(|&i| self.running(i) && self.span(i).contains(&k))
            .unwrap_or(k / 48)
    }
    fn fifo(&self, i: usize) -> Option<usize> {
        let c = &self.ch[i];
        (c.apb < WORDS && self.span(i).contains(&c.apb)).then_some(c.apb)
    }
    fn apb_error(&mut self, i: usize, owner: bool) {
        self.ch[i].flags |= 1
            << if owner {
                25
            } else if i < 4 {
                26
            } else {
                27
            };
        self.raw |= 1 << if i < 4 { 4 + i } else { 16 + i }
    }
    fn apb_step(&mut self, i: usize) {
        let end = self.span(i).end;
        let c = &mut self.ch[i];
        c.apb += 1;
        if c.apb == end
            && if i < 4 {
                bit(c.conf, 4)
            } else {
                bit(c.conf1, 13)
            }
        {
            c.apb = 48 * i
        }
    }
    pub fn peek(&self, off: u32) -> Option<u32> {
        if off & 3 != 0 {
            return None;
        }
        let k = (off / 4) as usize;
        Some(match off {
            0..=0x1c if self.sys & 5 == 0 => self.ram[self.fifo(k)?],
            0x20..=0x2c => self.ch[k - 8].conf,
            0x30..=0x4c => {
                let c = &self.ch[4 + (k - 12) / 2];
                if k & 1 == 0 {
                    c.conf
                } else {
                    c.conf1
                }
            }
            0x50..=0x6c => {
                let i = k - 20;
                let c = &self.ch[i];
                c.ptr as u32
                    | (c.apb as u32) << 11
                    | u32::from(self.active & (1 << i) != 0) << 22
                    | c.flags
            }
            0x70 => self.raw,
            0x74 => self.raw & self.ena,
            0x78 => self.ena,
            0x7c => 0,
            0x80..=0x9c => self.ch[k - 32].carrier,
            0xa0..=0xbc => self.ch[k - 40].limit,
            0xc0 => self.sys,
            0xc4 => self.sim,
            0xc8 => 0,
            0xcc => self.date,
            0x800..=0xdfc if self.sys & 5 == 1 => self.ram[k - 512],
            _ => return None,
        })
    }
    pub fn read(&mut self, off: u32) -> Option<u32> {
        if off <= 0x1c {
            let i = (off / 4) as usize;
            if i < 4 || self.sys & 5 != 0 {
                return None;
            }
            if bit(self.ch[i].conf1, 3) || self.fifo(i).is_none() {
                self.apb_error(i, bit(self.ch[i].conf1, 3));
                return None;
            }
            let v = self.peek(off)?;
            self.apb_step(i);
            return Some(v);
        }
        if (0x800..=0xdfc).contains(&off) && self.sys & 5 == 1 {
            let i = self.owner((off as usize - 0x800) / 4);
            if i >= 4 && bit(self.ch[i].conf1, 3) {
                self.apb_error(i, true);
                return None;
            }
        }
        self.peek(off)
    }
    pub fn write(&mut self, off: u32, v: u32) -> Result<(), &'static str> {
        if off & 3 != 0 {
            return Err("unaligned RMT access");
        }
        let k = (off / 4) as usize;
        match off {
            0..=0x1c if k < 4 && self.sys & 5 == 0 => {
                let Some(p) = self.fifo(k) else {
                    self.apb_error(k, false);
                    return Err("RMT FIFO full");
                };
                self.ram[p] = v;
                self.apb_step(k);
            }
            0x800..=0xdfc if self.sys & 5 == 1 => {
                let i = self.owner(k - 512);
                if i >= 4 && bit(self.ch[i].conf1, 3) {
                    self.apb_error(i, true);
                    return Err("RMT RAM owned by receiver");
                }
                self.ram[k - 512] = v
            }
            0x20..=0x2c => {
                let i = k - 8;
                let c = &mut self.ch[i];
                let mask = if i == 3 { 0x3ffffff } else { 0x1ffffff };
                if v & !mask != 0 {
                    return Err("reserved TX field");
                }
                if (self.active | self.armed) & (1 << i) != 0 && (v ^ c.conf) & 0xf0000 != 0 {
                    return Err("active TX span change");
                }
                if (self.active | self.armed) & (1 << i) != 0
                    && (bit(v, 25)
                        || bit(v, 24) && bit(v, 21) && !bit(v, 20) && !(c.stop || bit(v, 7)))
                {
                    return Err("unsupported active TX carrier or RMT GDMA");
                }
                c.conf = v & !(7 | 128 | 1 << 23 | 1 << 24);
                c.stop |= bit(v, 7);
                if bit(v, 1) {
                    c.ptr = 48 * i;
                    c.flags &= !(1 << 25)
                }
                if bit(v, 2) {
                    c.apb = 48 * i;
                    c.flags &= !(1 << 26)
                }
                if bit(v, 24) {
                    if self.active & (1 << i) != 0 && (c.live ^ c.conf) & 0xff00 != 0 {
                        let div = (c.conf >> 8) as u8;
                        c.rephase(self.edges, false, if div == 0 { 256 } else { div.into() });
                    }
                    c.live = c.conf;
                    c.live_limit = c.limit;
                    if bit(c.live, 6) && self.active & (1 << i) == 0 {
                        c.level = bit(c.live, 5)
                    }
                    if c.stop {
                        c.stop = false;
                        let level = c.level;
                        if self.running(i) {
                            self.tx_end(i, level)
                        }
                    }
                }
                if bit(v, 0) {
                    self.start(i)?
                }
            }
            0x30..=0x4c => {
                let i = 4 + (k - 12) / 2;
                let c = &mut self.ch[i];
                if k & 1 == 0 {
                    if v & !(if i == 7 { 0x3fffffff } else { 0x3f7fffff }) != 0 {
                        return Err("reserved RX field");
                    }
                    if self.active & (1 << i) != 0 && (v ^ c.conf) & 0xf000000 != 0 {
                        return Err("active RX span change");
                    }
                    if self.active & (1 << i) != 0 && bit(v, 23) {
                        return Err("unsupported active RMT GDMA");
                    }
                    c.conf = v;
                } else {
                    if v >> 16 != 0 {
                        return Err("reserved RX field");
                    }
                    if self.active & (1 << i) != 0 && bit(v, 15) && bit(v, 0) && bit(c.conf, 28) {
                        return Err("unsupported active RX carrier");
                    }
                    c.conf1 = v & 0x3ff9;
                    if bit(v, 1) {
                        c.ptr = i * 48;
                        c.flags &= !((1 << 25) | (1 << 26));
                        c.low = None;
                    }
                    if bit(v, 2) {
                        c.apb = i * 48;
                        c.flags &= !(1 << 27)
                    }
                    if bit(v, 15) {
                        let old = c.live1;
                        if self.active & (1 << i) != 0 && (c.live ^ c.conf) & 255 != 0 {
                            let div = c.conf as u8;
                            c.rephase(self.edges, true, if div == 0 { 256 } else { div.into() });
                        }
                        c.live = c.conf;
                        c.live1 = c.conf1;
                        c.live_limit = c.limit;
                        if bit(c.live1, 0) && !bit(old, 0) {
                            self.start(i)?
                        } else if !bit(c.live1, 0) {
                            self.halt(i)
                        }
                    }
                }
            }
            0x70 | 0x7c => self.raw &= !v,
            0x78 => self.ena = v & MASK,
            0x80..=0x9c => self.ch[k - 32].carrier = v,
            0xa0..=0xbc => {
                let i = k - 40;
                let c = &mut self.ch[i];
                c.limit = v & if i < 4 { 0x2fffff } else { 511 };
                if bit(v, 20) {
                    c.loops = 0
                }
            }
            0xc0 => {
                let changed = (self.sys ^ v) & 0x03fffff0 != 0;
                if (self.active | self.armed) != 0
                    && (bit(v, 2)
                        || !matches!(v >> 24 & 3, 1 | 3)
                        || v >> 12 & 63 != 0 && v >> 12 & 63 >= v >> 18 & 63)
                {
                    return Err("unsupported active RMT clock/power");
                }
                if !bit(self.sys, 2) && bit(v, 2) {
                    self.ram.fill(0)
                }
                self.sys = v & 0x87ffffff;
                if changed {
                    self.epoch()
                }
            }
            0xc4 => {
                if self.armed != 0 && (v & 31) != self.sim {
                    return Err("cannot change an armed RMT sync group");
                }
                self.sim = v & 31;
            }
            0xc8 => {
                for i in 0..8 {
                    if bit(v, i as u8) {
                        let c = &mut self.ch[i];
                        let div = c.divider(i >= 4);
                        c.rephase(self.edges, i >= 4, div);
                    }
                }
            }
            0xcc => self.date = v & 0xfffffff,
            _ => return Err("unknown, gated or read-only RMT register"),
        }
        Ok(())
    }
    #[cfg(test)]
    pub(in crate::chip::esp32s3) fn corrupt_timer(&mut self) {
        self.ch[0].expires = Some(0);
    }
    pub fn valid(&self, apb: u64) -> bool {
        self.raw & !MASK == 0
            && self.ena & !MASK == 0
            && self.armed & !15 == 0
            && self.armed & self.active == 0
            && (self.armed == 0 || bit(self.sim, 4) && u32::from(self.armed) & !self.sim == 0)
            && self.sys & !0x87ffffff == 0
            && self.sim <= 31
            && self.rem < self.ratio().2
            && u128::from(self.elapsed) < self.duration(1, apb)
            && self.ch.iter().enumerate().all(|(i, c)| {
                c.ptr <= WORDS
                    && c.apb <= WORDS
                    && c.origin <= self.edges
                    && c.ticks_at_origin <= c.origin
                    && c.retired < 512
                    && c.loops < 1024
                    && c.last.is_none_or(|t| t <= c.tick(self.edges, true))
                    && (self.active & (1 << i) != 0
                        || c.expires.is_none()
                            && c.candidate.is_none()
                            && c.last.is_none()
                            && c.low.is_none())
                    && (i >= 4 || self.active & (1 << i) == 0 || c.expires.is_some())
                    && (i < 4 || c.last.is_some() == c.expires.is_some())
                    && (!self.running(i)
                        || self.validate_start(i).is_ok()
                            && (self.span(i).contains(&c.ptr)
                                || i >= 4 && c.ptr == self.span(i).end))
                    && c.expires
                        .is_none_or(|e| e > self.edges && e - self.edges <= 32768 * 256)
                    && c.candidate.is_none_or(|(v, e)| {
                        i >= 4 && c.input == Some(!v) && e > self.edges && e - self.edges <= 256
                    })
            })
    }
}
