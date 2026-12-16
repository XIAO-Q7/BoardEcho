//! ESP32-S3 motor PWM. All deadlines use the shared 480 MHz board timebase.
//! The state is anchored at the last event, write or changed input; observing
//! an interior timer count projects from the anchor without changing it.
mod operator;
mod timer;
use operator::{Carrier, Operator};
use timer::Timer;

pub(in crate::chip::esp32s3) const BASE: [u64; 2] = [0x6001_e000, 0x6002_c000];
pub(in crate::chip::esp32s3) const GATE: [u8; 2] = [17, 20];
const IRQ: u32 = 0x3fff_ffff;
// Register indices in 32-bit words. Status and pulse lanes have no backing RAM.
const SYN: usize = 13;
const SEL: usize = 14;
const fn t(i: usize) -> usize {
    1 + 4 * i
}
const fn o(i: usize) -> usize {
    15 + 14 * i
}
const FLT: usize = 57;
const CAP: usize = 58;
const PHASE: usize = 59;
const CH: usize = 60;
const UPDATE: usize = 67;
const ENA: usize = 68;
const RAW: usize = 69;
const CLR: usize = 71;
fn mask(w: usize) -> Option<u32> {
    Some(match w {
        0 => 255,
        1..=12 => [0x3ff_ffff, 31, 0x1f_ffff, 0][(w - 1) % 4],
        SYN => 0xfff,
        SEL => 63,
        15..=56 => [
            0xff, 0xffff, 0xffff, 0x3ff, 0xffff, 0xff_ffff, 0xff_ffff, 0x3ffff, 0xffff, 0xffff,
            0x3fff, 0xff_ffff, 31, 0,
        ][(w - 15) % 14],
        FLT => 63,
        CAP => 31,
        PHASE => u32::MAX,
        60..=62 => 0xfff,
        63..=66 => 0,
        UPDATE => 255,
        ENA => IRQ,
        69..=71 => 0,
        72 => 1,
        73 => 0xfff_ffff,
        _ => return None,
    })
}
fn encoded(w: usize, v: u32) -> bool {
    if (1..=12).contains(&w) && (w - 1) % 4 == 1 {
        v & 7 < 5
    } else if w == SEL {
        (0..3).all(|i| v >> (2 * i) & 3 != 3)
    } else if (15..=56).contains(&w) && (w - 15) % 14 == 3 {
        v >> 4 & 7 <= 4 && v >> 7 & 7 <= 4
    } else {
        true
    }
}
#[derive(Clone, Copy, PartialEq, Default, Debug)]
struct Channel {
    progress: u8,
    paired: bool,
    value: u32,
    negative: bool,
}
#[derive(Clone, PartialEq, Debug)]
pub(in crate::chip::esp32s3) struct Group {
    regs: [u32; 74],
    timers: [Timer; 3],
    ops: [Operator; 3],
    time: u64,
    gfrac: u64,
    afrac: u64,
    count: u32,
    channels: [Channel; 3],
    raw: u32,
    inputs: [Option<bool>; 9],
    // APB synchronizer (first, second) then PWM-clock qualification.
    stages: [u8; 2],
    faults: u8,
    invalid_phase: bool,
}
impl Default for Group {
    fn default() -> Self {
        let mut regs = [0; 74];
        for i in 0..3 {
            regs[t(i)] = 0xff00;
            regs[o(i) + 4] = 32;
            regs[o(i) + 7] = 0x18000;
        }
        regs[UPDATE] = 0x55;
        regs[73] = 0x0210_7230;
        Self {
            regs,
            timers: Default::default(),
            ops: Default::default(),
            time: 0,
            gfrac: 0,
            afrac: 0,
            count: 0,
            channels: Default::default(),
            raw: 0,
            inputs: [None; 9],
            stages: [0; 2],
            faults: 0,
            invalid_phase: false,
        }
    }
}
fn divide(f: u64, dq: u64, period: u64) -> (u64, u64) {
    // Dividing the two pieces separately also works near the end of u64 time.
    let r = f + dq % period;
    (dq / period + r / period, r % period)
}
fn eligible(method: u32, event: u32, inhibit: u32) -> bool {
    method == 0 || method & inhibit == 0 && method & event != 0
}
impl Group {
    fn g(&self) -> u64 {
        3 * (1 + u64::from(self.regs[0]))
    }
    fn mode(&self, i: usize) -> u32 {
        self.regs[t(i) + 1] >> 3
    }
    fn selected(&self, i: usize) -> usize {
        (self.regs[SEL] >> (2 * i) & 3) as usize
    }
    pub fn irq(&self) -> bool {
        self.raw & self.regs[ENA] != 0
    }
    pub fn output(&self) -> u16 {
        self.ops.iter().enumerate().fold(0, |bits, (i, p)| {
            bits | ((u16::from(p.output(0)) | u16::from(p.output(1)) << 1) << (2 * i))
        })
    }
    fn listens(&self, i: usize) -> bool {
        match i {
            0..=2 => {
                (0..3).any(|j| self.regs[SYN] >> (3 * j) & 7 == 4 + i as u32)
                    || self.regs[CAP] & 2 != 0 && self.regs[CAP] >> 2 == 4 + i as u32
            }
            3..=5 => self.regs[FLT] & (1 << (i - 3)) != 0,
            _ => self.regs[CH + i - 6] & 1 != 0,
        }
    }
    pub fn listening(&self) -> bool {
        (0..9).any(|i| self.listens(i))
    }
    fn target_faults(&self) -> u8 {
        (0..3).fold(0, |bits, i| {
            let v = self.regs[FLT];
            let bit = 1 << i;
            bits | if v & u32::from(bit) != 0
                && self.inputs[3 + i].map_or(self.faults & bit != 0, |x| x == (v & (8 << i) != 0))
            {
                bit
            } else {
                0
            }
        })
    }
    fn pt_distance(&self, i: usize, n: u64) -> u64 {
        let tm = &self.timers[i];
        (n * (1 + u64::from(tm.divisor)) - u64::from(tm.fraction)) * self.g() - self.gfrac
    }
    fn edges(&self, i: usize) -> Option<u64> {
        let tm = &self.timers[i];
        let mode = self.mode(i);
        if !tm.running || mode == 0 {
            return None;
        }
        let mut d = tm.distance(mode, 0)?;
        d = d.min(tm.distance(mode, tm.period)?);
        for (j, p) in self.ops.iter().enumerate() {
            if self.selected(j) == i {
                for v in p.cmp {
                    if let Some(n) = tm.distance(mode, v) {
                        d = d.min(n)
                    }
                }
            }
        }
        Some(self.pt_distance(i, d))
    }
    fn distance(&self, apb: u64) -> Option<u64> {
        let mut next = None;
        let mut add = |q| {
            next = Some(next.map_or(q, |n: u64| n.min(q)));
        };
        if self.target_faults() != self.stages[0] || self.stages[0] != self.stages[1] {
            add(apb - self.afrac)
        }
        if self.stages[1] != self.faults {
            add(self.g() - self.gfrac)
        }
        for i in 0..3 {
            if let Some(q) = self.edges(i) {
                add(q)
            }
            let p = &self.ops[i];
            if p.sw.contains(&true) {
                add(self.g() - self.gfrac)
            }
            for d in &p.nodes {
                if d.left != 0 {
                    let n = u64::from(d.left);
                    add(if self.regs[o(i) + 7] & (1 << 17) != 0 {
                        self.pt_distance(self.selected(i), n)
                    } else {
                        n * self.g() - self.gfrac
                    });
                }
            }
            for c in p.carriers {
                if let Some(q) = c.remaining() {
                    add(q)
                }
            }
        }
        next
    }
    pub fn deadline(&self, apb: u64) -> Option<u64> {
        self.time.checked_add(self.distance(apb)?)
    }
    fn period(&mut self, i: usize) {
        let p = (self.regs[t(i)] >> 8) as u16;
        let mode = self.mode(i);
        let tm = &mut self.timers[i];
        if mode == 3 && p == 0 {
            return;
        }
        if tm.period != p {
            tm.period = p;
            tm.reenter = tm.value > p;
            if mode == 3 && !tm.reenter {
                if tm.value == 0 {
                    tm.down = false
                } else if tm.value == p {
                    tm.down = true
                }
            }
        }
    }
    // event bits: TEZ, TEP, sync; continuous force has its own five-bit map.
    fn transfer(&mut self, i: usize, event: u32, forced: bool) {
        if !forced && self.regs[UPDATE] & (1 | (4 << (2 * i))) != 1 | (4 << (2 * i)) {
            return;
        }
        let r = &self.regs[o(i)..];
        let p = &mut self.ops[i];
        for k in 0..2 {
            if forced || eligible(r[0] >> (4 * k) & 15, event, 8) {
                p.cmp[k] = r[1 + k] as u16;
                p.full[k] = false
            }
            if forced || eligible(r[3] & 15, event, 8) {
                p.actions[k] = r[5 + k]
            }
            let j = 1 - k;
            if forced || eligible(r[7] >> (4 * j) & 15, event, 8) {
                p.delay[k] = r[8 + j] as u16;
            }
        }
    }
    fn force_transfer(&mut self, i: usize, event: u32, forced: bool) {
        let v = self.regs[o(i) + 4];
        if forced
            || self.regs[UPDATE] & (1 | (4 << (2 * i))) == 1 | (4 << (2 * i))
                && eligible(v & 63, event, 32)
        {
            self.ops[i].force = [(v >> 6 & 3) as u8, (v >> 8 & 3) as u8];
        }
    }
    fn phase_ok(&self, i: usize) -> bool {
        let r = self.regs[t(i) + 2];
        let v = (r >> 4) as u16;
        let down = r & (1 << 20) != 0;
        let p = self.timers[i].period;
        v <= p && (self.mode(i) != 3 || (v != 0 || !down) && (v != p || down))
    }
    fn sync_graph(&self, ends: [u8; 3], external: u8, soft: u8) -> (u8, u8) {
        let mut out = soft;
        for (i, &e) in ends.iter().enumerate() {
            let sel = self.regs[t(i) + 2] >> 2 & 3;
            if sel == 1 && e & 1 != 0 || sel == 2 && e & 2 != 0 {
                out |= 1 << i
            }
        }
        loop {
            let prev = out;
            let mut taken = 0;
            for i in 0..3 {
                let mux = self.regs[SYN] >> (3 * i) & 7;
                if soft & (1 << i) != 0
                    || ((u32::from(out) << 1 | u32::from(external) << 4) >> mux) & 1 != 0
                {
                    let r = self.regs[t(i) + 2];
                    if r & 1 != 0 {
                        taken |= 1 << i
                    }
                    if r >> 2 & 3 == 0 {
                        out |= 1 << i
                    }
                }
            }
            if prev == out {
                return (out, taken);
            }
        }
    }
    fn boundary(
        &mut self,
        stepped: [bool; 3],
        ends: [u8; 3],
        external: u8,
        soft: u8,
        entered: u8,
        nci: [[u32; 2]; 3],
    ) {
        let (out, taken) = self.sync_graph(ends, external, soft);
        let g = self.g();
        for (i, &end) in ends.iter().enumerate() {
            let sync = taken & (1 << i) != 0;
            if sync && !self.phase_ok(i) {
                self.invalid_phase = true;
            } else if sync {
                let r = self.regs[t(i) + 2];
                let mode = self.mode(i);
                let tm = &mut self.timers[i];
                tm.value = (r >> 4) as u16;
                tm.down = match mode {
                    1 => false,
                    2 => true,
                    _ => r & (1 << 20) != 0,
                };
                tm.fraction = 0;
                tm.first = false;
                tm.reenter = false;
            }
            if self.regs[UPDATE] & 1 != 0
                && eligible(
                    self.regs[t(i)] >> 24,
                    u32::from(end & 1) | u32::from(sync) << 1,
                    4,
                )
            {
                self.period(i)
            }
        }
        let cap = self.regs[CAP];
        if cap & 2 != 0 && (u32::from(out) << 1 | u32::from(external) << 4) & (1 << (cap >> 2)) != 0
        {
            self.count = self.regs[PHASE]
        }
        for (i, one) in nci.into_iter().enumerate() {
            let ti = self.selected(i);
            let sync = taken & (1 << ti) != 0;
            let end = u32::from(ends[ti]);
            self.transfer(i, end | u32::from(sync) << 2, false);
            let mut events = end;
            for k in 0..2 {
                if stepped[ti] && !sync && self.ops[i].cmp[k] == self.timers[ti].value {
                    events |= 4 << k;
                    self.raw |= 1 << (15 + i + 3 * k);
                }
                let s = self.regs[o(i) + 3] >> (4 + k * 3) & 7;
                if u32::from(entered) & (1 << s) != 0 || s == 3 && sync {
                    events |= 16 << k
                }
            }
            self.force_transfer(i, events & 15 | u32::from(sync) << 4, false);
            let down = self.timers[ti].down;
            self.ops[i].generate(events as u8, down, one);
            self.ops[i].pipe(self.regs[o(i) + 7], self.regs[o(i) + 10], g);
            let cfg = self.regs[o(i) + 11];
            for kind in 0..2 {
                let v = cfg >> (4 * kind);
                let live = (0..3).any(|j| v & (8 >> j) != 0 && self.faults & (1 << j) != 0)
                    || self.ops[i].sw[kind] && v & 1 != 0;
                let p = &mut self.ops[i];
                let refresh = kind == 0 && end & (self.regs[o(i) + 12] >> 1 & 3) != 0;
                if live && (!p.live[kind] && (kind == 0 || !p.latched[kind]) || refresh) {
                    p.trip(kind, cfg, down);
                    self.raw |= 1 << (21 + i + 3 * kind);
                } else if refresh && !live {
                    p.release(0)
                }
                p.live[kind] = live;
            }
        }
    }
    /// Advance no further than the earliest outstanding event.
    pub fn advance(&mut self, now: u64, apb: u64) {
        let dq = now - self.time;
        if dq == 0 {
            return;
        }
        let g = self.g();
        let (gt, gf) = divide(self.gfrac, dq, g);
        let (at, af) = divide(self.afrac, dq, apb);
        self.gfrac = gf;
        self.afrac = af;
        self.time = now;
        if self.regs[CAP] & 1 != 0 {
            self.count = self.count.wrapping_add(at as u32)
        }
        let target = self.target_faults();
        let old = self.faults;
        if gt != 0 && gf == 0 {
            self.faults = self.stages[1]
        }
        if at != 0 && af == 0 {
            self.stages = [target, self.stages[0]];
        }
        let entered = self.faults & !old;
        self.raw |= u32::from(entered) << 9 | u32::from(old & !self.faults) << 12;
        let mut stepped = [false; 3];
        let mut ends = [0; 3];
        let mut pt = [0; 3];
        for i in 0..3 {
            let mode = self.mode(i);
            let tm = &mut self.timers[i];
            let (ticks, f) = divide(u64::from(tm.fraction), gt, 1 + u64::from(tm.divisor));
            tm.fraction = f as u8;
            pt[i] = ticks;
            let first = tm.first;
            stepped[i] = tm.step(mode, ticks);
            if stepped[i] {
                let zero = tm.value == 0;
                let peak = tm.value == tm.period;
                ends[i] = u8::from(zero) | u8::from(peak) << 1;
                self.raw |= u32::from(zero) << (3 + i) | u32::from(peak) << (6 + i);
                let cmd = self.regs[t(i) + 1] & 7;
                if (zero && matches!(cmd, 0 | 3) || peak && matches!(cmd, 1 | 4))
                    && !(first && cmd >= 3)
                {
                    tm.running = false;
                    self.regs[t(i) + 1] &= !7;
                    self.raw |= 1 << i;
                }
            }
        }
        for i in 0..3 {
            let ticks = if self.regs[o(i) + 7] & (1 << 17) != 0 {
                pt[self.selected(i)]
            } else {
                gt
            };
            self.ops[i].elapse(ticks, dq, self.regs[o(i) + 10], g);
            if gt != 0 {
                self.ops[i].sw = [false; 2]
            }
        }
        self.boundary(stepped, ends, 0, 0, entered, [[0; 2]; 3]);
    }
    fn normalized(&self, levels: [Option<bool>; 9]) -> [Option<bool>; 9] {
        std::array::from_fn(|i| {
            if !self.listens(i) {
                None
            } else {
                let invert = if i < 3 {
                    self.regs[SYN] & (1 << (9 + i)) != 0
                } else {
                    i >= 6 && self.regs[CH + i - 6] & 0x800 != 0
                };
                levels[i].map(|b| b ^ invert)
            }
        })
    }
    pub fn settled(&self, levels: [Option<bool>; 9]) -> bool {
        self.inputs == self.normalized(levels)
    }
    pub fn sample(&mut self, levels: [Option<bool>; 9], now: u64, apb: u64) -> bool {
        let levels = self.normalized(levels);
        if levels == self.inputs {
            return false;
        }
        self.advance(now, apb);
        let old = std::mem::replace(&mut self.inputs, levels);
        let mut ext = 0;
        for i in 0..3 {
            if old[i] == Some(false) && levels[i] == Some(true) {
                ext |= 1 << i
            }
        }
        if ext != 0 {
            self.boundary([false; 3], [0; 3], ext, 0, 0, [[0; 2]; 3]);
        }
        for i in 0..3 {
            let r = self.regs[CH + i];
            let ch = &mut self.channels[i];
            let (Some(a), Some(b)) = (old[6 + i], levels[6 + i]) else {
                ch.progress = 0;
                ch.paired = false;
                continue;
            };
            if a == b {
                continue;
            }
            let n = (r >> 3 & 255) as u8;
            let pass = if b {
                ch.paired = ch.progress == n;
                ch.progress = if ch.paired { 0 } else { ch.progress + 1 };
                ch.paired
            } else {
                let pass = n == 0 || ch.paired;
                ch.paired = false;
                pass
            };
            if pass && r & (if b { 4 } else { 2 }) != 0 {
                ch.value = self.count;
                ch.negative = !b;
                self.raw |= 1 << (27 + i);
            }
        }
        true
    }
    pub fn take_invalid_phase(&mut self) -> bool {
        std::mem::take(&mut self.invalid_phase)
    }
    pub fn resume(&mut self, now: u64) {
        self.time = now;
        self.inputs = [None; 9];
    }
    pub fn apb_changed(&mut self) {
        self.afrac = 0
    }
    pub fn peek(&self, off: u32, now: u64) -> Option<u32> {
        if off & 3 != 0 {
            return None;
        }
        let w = (off / 4) as usize;
        let v = *self.regs.get(w)?;
        Some(match w {
            4 | 8 | 12 => {
                let i = w / 4 - 1;
                let mut tm = self.timers[i];
                let gt = divide(self.gfrac, now - self.time, self.g()).0;
                let n = divide(u64::from(tm.fraction), gt, 1 + u64::from(tm.divisor)).0;
                tm.step(self.mode(i), n);
                tm.status(self.mode(i))
            }
            15..=56 if (w - 15).is_multiple_of(14) => {
                let [a, b] = self.ops[(w - 15) / 14].full;
                v | u32::from(a) << 8 | u32::from(b) << 9
            }
            15..=56 if (w - 15) % 14 == 13 => {
                let [a, b] = self.ops[(w - 15) / 14].live;
                u32::from(a) | u32::from(b) << 1
            }
            FLT => v | u32::from(self.faults) << 6,
            63..=65 => self.channels[w - 63].value,
            66 => (0..3).fold(0, |m, i| m | u32::from(self.channels[i].negative) << i),
            RAW => self.raw,
            70 => self.raw & self.regs[ENA],
            _ => v,
        })
    }
    pub fn write(&mut self, off: u32, val: u32, now: u64, apb: u64) -> Result<(), &'static str> {
        if off & 3 != 0 {
            return Err("unaligned MCPWM register");
        }
        let w = (off / 4) as usize;
        let m = mask(w).ok_or("unknown MCPWM register")?;
        let extra = match w {
            15 | 29 | 43 => 0x300,
            FLT => 0x1c0,
            CAP => 32,
            60..=62 => 0x1000,
            CLR => IRQ,
            _ => 0,
        };
        if m | extra == 0 {
            return Err("read-only MCPWM register");
        }
        // The v5.5 group allocator acknowledges UINT32_MAX at power-on.
        // CLR is a pulse port: accept this clear-all idiom without creating
        // either reserved interrupt. Configuration and other masks stay strict.
        let val = if w == CLR && val == u32::MAX {
            IRQ
        } else {
            val
        };
        if val & !(m | extra) != 0 {
            return Err("reserved MCPWM bit");
        }
        let v = val & m;
        if !encoded(w, v) {
            return Err("reserved MCPWM selector or command");
        }
        let old = self.regs[w];
        let global = w == UPDATE && (old ^ v) & 2 != 0;
        for i in 0..3 {
            if (w == t(i) && self.mode(i) == 3 && (v >> 8) as u16 == 0)
                || (w == t(i) + 1
                    && v >> 3 == 3
                    && (self.timers[i].period == 0 || (self.regs[t(i)] >> 8) as u16 == 0))
            {
                return Err("zero symmetric MCPWM period");
            }
        }
        let soft = if (1..=12).contains(&w) && (w - 1) % 4 == 2 && (v ^ old) & 2 != 0 {
            1 << ((w - 1) / 4)
        } else {
            0
        };
        if soft != 0 {
            self.regs[w] = v;
            let (_, sinks) = self.sync_graph([0; 3], 0, soft);
            let valid = (0..3).all(|i| sinks & (1 << i) == 0 || self.phase_ok(i));
            self.regs[w] = old;
            if !valid {
                return Err("invalid applied MCPWM sync phase");
            }
        }
        self.advance(now, apb);
        self.regs[w] = v;
        let mut nci = [[0; 2]; 3];
        if w == 0 && old != v {
            self.gfrac = 0;
            for p in &mut self.ops {
                p.carriers = [Carrier::Closed; 2]
            }
        }
        if w == CLR {
            self.raw &= !val
        }
        if w == CAP && val & 34 == 34 {
            self.count = self.regs[PHASE]
        }
        for (i, one) in nci.iter_mut().enumerate() {
            let mode = self.mode(i);
            let tr = t(i);
            let op = o(i);
            if global || self.regs[UPDATE] & 1 != 0 && self.regs[tr] >> 24 == 0 {
                self.period(i)
            }
            let tm = &mut self.timers[i];
            if w == tr + 1 {
                let cmd = v & 7;
                if cmd >= 2 && (!tm.running || old >> 3 == 0 && mode != 0) {
                    tm.divisor = self.regs[tr] as u8;
                    tm.fraction = 0;
                    tm.running = true;
                }
                if old >> 3 != mode && mode != 0 {
                    tm.down = mode == 2
                        || mode == 3 && (tm.value == tm.period || tm.value != 0 && tm.down);
                }
            }
            if global && tm.divisor != self.regs[tr] as u8 {
                tm.divisor = self.regs[tr] as u8;
                tm.fraction = 0
            }
            if w == CH + i {
                if (old ^ v) & 0xff9 != 0 {
                    self.inputs[6 + i] = None;
                    self.channels[i].progress = 0;
                    self.channels[i].paired = false
                }
                if val & 0x1001 == 0x1001 {
                    self.channels[i].value = self.count;
                    self.raw |= 1 << (27 + i)
                }
            }
            let p = &mut self.ops[i];
            if w == op + 1 || w == op + 2 {
                p.full[w - op - 1] = true
            }
            if w == op + 4 {
                for (k, a) in one.iter_mut().enumerate() {
                    if (old ^ v) & (1 << (10 + 3 * k)) != 0 {
                        *a = v >> (11 + 3 * k) & 3
                    }
                }
            }
            if w == op + 10 && old != v {
                p.carriers = [Carrier::Closed; 2]
            }
            if w == op + 12 {
                for k in 0..2 {
                    if (old ^ v) & (8 << k) != 0 && self.regs[op + 11] & (1 << (4 * k)) != 0 {
                        // A second SW toggle is a new CBC action even inside
                        // the first request interval.
                        if k == 0 {
                            p.live[k] = false;
                        }
                        p.sw[k] = true;
                    }
                }
            }
            let forced = global || w == UPDATE && (old ^ v) & (8 << (2 * i)) != 0;
            self.transfer(i, 0, forced);
            self.force_transfer(i, 0, forced);
        }
        self.boundary([false; 3], [0; 3], 0, soft, 0, nci);
        for i in 0..3 {
            if w == o(i) + 12 && old & 1 == 0 && v & 1 != 0 && !self.ops[i].live[1] {
                self.ops[i].release(1)
            }
        }
        Ok(())
    }
    pub fn valid(&self, now: u64, apb: u64, clocked: bool, reset: bool) -> bool {
        if reset {
            return self == &Self::default();
        }
        if self.invalid_phase
            || self.time > now
            || self.raw & !IRQ != 0
            || self.stages.iter().any(|v| *v > 7)
            || self.faults > 7
            || self
                .regs
                .iter()
                .enumerate()
                .any(|(i, &v)| v & !mask(i).unwrap() != 0 || !encoded(i, v))
            || self.gfrac >= self.g()
            || self.afrac >= apb
        {
            return false;
        }
        for i in 0..3 {
            let tm = &self.timers[i];
            let updates = self.regs[UPDATE] & 1 != 0;
            if updates && self.regs[t(i)] >> 24 == 0 && tm.period != (self.regs[t(i)] >> 8) as u16 {
                return false;
            }
            let mode = self.mode(i);
            let p = &self.ops[i];
            let r = &self.regs[o(i)..];
            if !tm.valid_position(mode)
                || tm.reenter != (tm.value > tm.period)
                || mode == 3 && (tm.period == 0 || (self.regs[t(i)] >> 8) as u16 == 0)
                || !tm.running && self.regs[t(i) + 1] & 7 >= 2
                || mode == 3
                    && !tm.first
                    && !tm.reenter
                    && (tm.value == 0 && tm.down || tm.value == tm.period && !tm.down)
            {
                return false;
            }
            if self.channels[i].progress > (self.regs[CH + i] >> 3 & 255) as u8
                || self.channels[i].paired && self.inputs[6 + i] != Some(true)
            {
                return false;
            }
            for k in 0..2 {
                let d = p.nodes[k];
                if updates
                    && self.regs[UPDATE] & (4 << (2 * i)) != 0
                    && (r[0] >> (4 * k) & 15 == 0 && p.full[k]
                        || r[3] & 15 == 0 && p.actions[k] != r[5 + k]
                        || r[7] >> (4 * (1 - k)) & 15 == 0 && u32::from(p.delay[k]) != r[9 - k]
                        || r[4] & 63 == 0 && u32::from(p.force[k]) != r[4] >> (6 + 2 * k) & 3)
                {
                    return false;
                }
                if matches!(p.force[k], 1 | 2) && p.gen[k] != (p.force[k] == 2) {
                    return false;
                }
                if !p.full[k] && u32::from(p.cmp[k]) != r[1 + k]
                    || p.force[k] > 3
                    || p.actions[k] > 0xff_ffff
                    || d.loaded > 65536
                    || d.left > d.loaded
                    || (d.left != 0) != (d.input != d.level)
                    || d.left != 0 && d.input != (k == 0)
                    || !p.latched[k] && p.brakes[k] != [None; 2]
                {
                    return false;
                }
                let c = p.carriers[k];
                let unit = self.g() * u64::from(1 + (r[10] >> 1 & 15));
                let duty = u64::from(r[10] >> 5 & 7);
                if (r[10] & 1 == 0 && c != Carrier::Closed)
                    || match c {
                        Carrier::Low(n) => n == 0 || n > (8 - duty) * unit || duty == 0,
                        Carrier::High(n) => n == 0 || n > duty * unit,
                        Carrier::First(n) => {
                            n == 0 || n > 8 * unit * u64::from(1 + (r[10] >> 8 & 15))
                        }
                        Carrier::Silent => duty != 0,
                        _ => false,
                    }
                {
                    return false;
                }
                let fh = r[11] >> (4 * k);
                let live = p.sw[k] && fh & 1 != 0
                    || (0..3).any(|j| fh & (8 >> j) != 0 && self.faults & (1 << j) != 0);
                if p.live[k] != live || live && !p.latched[k] {
                    return false;
                }
            }
            let mut view = p.clone();
            view.pipe(r[7], r[10], self.g());
            if view != *p {
                return false;
            }
        }
        !clocked
            || self
                .distance(apb)
                .is_none_or(|d| d != 0 && self.time.checked_add(d).is_some_and(|q| q > now))
    }
    #[cfg(test)]
    pub fn corrupt(&mut self, i: usize) {
        match i {
            0 => self.regs[SEL] = 3,
            1 => self.raw = 1 << 30,
            2 => self.time = u64::MAX,
            3 => self.timers[2].fraction = 1,
            4 => self.ops[1].nodes[0].left = 2,
            5 => self.ops[0].carriers[0] = Carrier::High(1),
            6 => self.ops[2].live[0] = true,
            7 => self.channels[0].progress = 1,
            8 => self.ops[1].cmp[0] = 12,
            _ => self.ops[0].post[0] = true,
        }
    }
}

pub(in crate::chip::esp32s3) const TIMED: u32 = 32;
pub(in crate::chip::esp32s3) const RX: u32 = 64;
pub(in crate::chip::esp32s3) const ON: u32 = 128;
#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub(in crate::chip::esp32s3) struct Summary {
    pub data: u16,
    pub irq: u8,
    pub rx: u8,
    on: u8,
    pub due: [Option<u64>; 2],
}
impl Summary {
    pub fn update(&mut self, i: usize, p: &Group, on: bool, apb: u64) {
        let bit = 1 << i;
        self.data = (self.data & !(63 << (6 * i))) | p.output() << (6 * i);
        self.on = (self.on & !bit) | u8::from(on) << i;
        self.irq = (self.irq & !bit) | u8::from(on && p.irq()) << i;
        self.rx = (self.rx & !bit) | u8::from(on && p.listening()) << i;
        self.due[i] = if on { p.deadline(apb) } else { None };
    }
    pub fn flags(&self) -> u32 {
        (if self.on != 0 { ON } else { 0 })
            | (if self.rx != 0 { RX } else { 0 })
            | (if self.due != [None; 2] { TIMED } else { 0 })
    }
}

#[cfg(test)]
impl Group {
    pub fn corrupt_timer_position(&mut self, n: usize) {
        let i = 2;
        match n {
            0 | 1 => {
                self.regs[t(i) + 1] = ((n + 1) << 3) as u32;
                self.timers[i].down = n == 0;
            }
            2 => self.timers[i].value = 1, // no first step or sync yet
            _ => {
                self.regs[t(i)] = 1 << 24; // staged zero peak in symmetric mode
                self.regs[t(i) + 1] = 3 << 3;
            }
        }
    }
}
