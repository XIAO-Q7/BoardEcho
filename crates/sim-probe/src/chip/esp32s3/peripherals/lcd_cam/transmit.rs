use super::*;
// Bit positions in the local drive vector follow the low 16 LCD data lanes.
const DE: u32 = 1 << 16;
const HS: u32 = 1 << 17;
const VS: u32 = 1 << 18;
const DC: u32 = 1 << 19;
#[derive(Clone, Copy, PartialEq, Default)]
enum Phase {
    #[default]
    Idle,
    Setup,
    Command,
    Dummy,
    Data,
    Hold,
    Finish,
    Raster,
}
#[derive(Clone, PartialEq, Default)]
pub(super) struct Transmitter {
    pub(super) cfg: LcdConfig,
    phase: Phase,
    remaining: u32,
    pub(super) fifo: VecDeque<(u8, bool)>,
    swapped: Option<(u8, bool)>,
    x: u32,
    y: u32,
    sample: bool,
    pclk: bool,
    terminal: bool,
    drive: u32,
    target: u32,
    delayed_bits: [u32; 2],
    pub(super) delayed: [Option<u64>; 2],
    div: Divider,
    pub(super) due: Option<u64>,
}
impl Transmitter {
    pub(super) fn idle_clock(&mut self, clk: u32) {
        self.pclk = bit(clk, 7)
    }
    pub(super) fn running(&self) -> bool {
        self.phase != Phase::Idle
    }
    fn interval(&mut self, clk: u32, pll: u64) -> u64 {
        self.div.next(ratio(clk, pll, true).unwrap())
    }
    pub(super) fn start(&mut self, c: LcdConfig, clk: u32, pll: u64, now: u64) {
        self.cfg = c;
        self.sample = false;
        self.terminal = false;
        self.x = 0;
        self.y = 0;
        self.div = Default::default();
        self.drive = if bit(c.misc, 31) { DC } else { 0 };
        if c.rgb() {
            self.drive |= (u32::from(bit(c.sync, 7)) * VS)
                | (u32::from(bit(c.sync, 23)) * HS)
                | (u32::from(bit(c.sync, 8)) * DE)
        }
        self.target = self.drive;
        self.idle_clock(clk);
        self.phase = if c.rgb() { Phase::Raster } else { Phase::Setup };
        self.remaining = if !c.rgb() && bit(c.misc, 26) {
            (c.misc >> 6 & 63) + 1
        } else {
            0
        };
        if self.phase == Phase::Setup && self.remaining == 0 {
            self.next_phase()
        }
        let d = self.interval(clk, pll);
        self.due = Some(now + if self.phase == Phase::Setup { d * 2 } else { d });
    }
    fn next_phase(&mut self) {
        use Phase::*;
        let u = self.cfg.user;
        (self.phase, self.remaining) = match self.phase {
            Setup if bit(u, 26) => (Command, 1 + u32::from(bit(u, 31))),
            Setup | Command if bit(u, 25) => (Dummy, 1 + (u >> 29 & 3)),
            Setup | Command | Dummy if bit(u, 24) => (Data, 1 + (u & 8191)),
            Setup | Command | Dummy | Data if bit(self.cfg.misc, 26) => {
                (Hold, 1 + (self.cfg.misc >> 12 & 8191))
            }
            _ => (Finish, 0),
        };
    }
    pub(super) fn stop(&mut self, clk: u32) {
        self.phase = Phase::Idle;
        self.due = None;
        self.sample = false;
        self.remaining = 0;
        self.idle_clock(clk);
        self.drive = (self.drive & !DC) | (u32::from(bit(self.cfg.misc, 31)) * DC);
        self.delayed = [None; 2];
        self.delayed_bits = [0; 2];
        self.swapped = None;
    }
    pub(super) fn flush(&mut self) {
        self.fifo.clear();
        self.swapped = None;
    }
    pub(super) fn outputs(&self, s: &mut Signals) {
        s.set(132, !self.running(), true);
        for i in 0..16 {
            s.set(
                133 + i,
                bit(self.drive, i.into()),
                usize::from(i) < 8 * self.cfg.width(),
            )
        }
        for (i, b) in [DE, HS, VS, DC].into_iter().enumerate() {
            s.set(150 + i as u8, self.drive & b != 0, true)
        }
        s.set(154, self.pclk, true);
    }
    pub(super) fn delayed_due(&self) -> Option<u64> {
        self.delayed.into_iter().flatten().min()
    }
    pub(super) fn publish_delayed(&mut self, now: u64) {
        for i in 0..2 {
            if self.delayed[i] == Some(now) {
                let m = self.delayed_bits[i];
                self.drive = (self.drive & !m) | (self.target & m);
                self.delayed_bits[i] = 0;
                self.delayed[i] = None;
            }
        }
    }
    fn launch(&mut self, v: u32, now: u64, clk: u32, pll: u64) {
        let diff = self.target ^ v;
        self.target = v;
        if self.cfg.lanes == 0 && self.cfg.delay == 0 {
            self.drive = v;
            return;
        }
        let mut changes = diff;
        while changes != 0 {
            let i = changes.trailing_zeros();
            let b = 1 << i;
            changes &= !b;
            let mode = if i < 16 {
                self.cfg.lanes >> (2 * i)
            } else {
                self.cfg.delay >> (2 * ((i - 15) % 4))
            } & 3;
            if mode == 0 {
                self.drive = (self.drive & !b) | (v & b)
            } else {
                let index = (mode - 1) as usize;
                self.delayed_bits[index] |= b;
                let (n, d) = ratio(clk, pll, false).unwrap();
                // Data launches at a master-clock boundary. Retiming occurs on the
                // selected master edge, even when the pixel prescaler is large.
                self.delayed[index] = Some(now + (n * u64::from(mode) / d).max(1));
            }
        }
    }
    fn ready(&self) -> bool {
        if self.swapped.is_some() {
            return true;
        }
        let pair = self.cfg.width() == 2 || bit(self.cfg.user, 19);
        self.fifo.len() >= if pair { 2 } else { 1 }
            || self.cfg.width() == 1 && self.fifo.front().is_some_and(|b| b.1)
    }
    pub(super) fn wake(&mut self, clk: u32, pll: u64, now: u64) {
        if self.phase == Phase::Data && self.due.is_none() && self.ready() {
            self.due = Some(now + self.interval(clk, pll))
        }
    }
    fn pixel(&mut self) -> Option<(u16, bool)> {
        if !self.ready() {
            return None;
        }
        let u = self.cfg.user;
        let rev = |b: u8| if bit(u, 21) { b.reverse_bits() } else { b };
        if let Some((b, end)) = self.swapped.take() {
            return Some((u16::from(rev(b)), end));
        }
        let (lo, end) = self.fifo.pop_front()?;
        if self.cfg.width() == 2 {
            let (hi, end2) = self.fifo.pop_front()?;
            let w = u16::from_le_bytes([rev(lo), rev(hi)]);
            Some((if bit(u, 22) { w.swap_bytes() } else { w }, end2))
        } else if bit(u, 19) && !end {
            let (b, last) = self.fifo.pop_front()?;
            self.swapped = Some((lo, last));
            Some((u16::from(rev(b)), false))
        } else {
            Some((u16::from(rev(lo)), end))
        }
    }
    fn raster(&mut self, raw: &mut u32) -> u32 {
        let c = self.cfg;
        let [ht, _, h0, v0, ha, va, hs, vs] = c.geometry();
        let line = (v0..v0 + va).contains(&self.y);
        let active = line && (h0..h0 + ha).contains(&self.x);
        let sync = (self.x + ht - (c.sync >> 24)) % ht < hs && (line || bit(c.sync, 9));
        if self.x == 0 && self.y == vs {
            *raw |= 1
        }
        let data = if active {
            self.pixel().map_or(0, |p| u32::from(p.0))
        } else {
            0
        };
        data | (u32::from(active ^ bit(c.sync, 8)) * DE)
            | (u32::from(sync ^ bit(c.sync, 23)) * HS)
            | (u32::from((self.y < vs) ^ bit(c.sync, 7)) * VS)
    }
    pub(super) fn edge(&mut self, clk: u32, pll: u64, latched: LcdConfig, now: u64, raw: &mut u32) {
        use Phase::*;
        let half = self.interval(clk, pll);
        self.due = Some(now + half);
        if self.sample {
            self.pclk = !bit(clk, 8);
            self.sample = false;
            if self.phase == Raster {
                self.x += 1;
                let [ht, vt, ..] = self.cfg.geometry();
                if self.x == ht {
                    self.x = 0;
                    self.y += 1
                }
                if self.y == vt {
                    self.y = 0;
                    if bit(latched.misc, 25) && latched.rgb() && latched.supported() {
                        self.cfg = latched
                    } else {
                        self.phase = Finish
                    }
                }
            } else if self.phase == Data && bit(self.cfg.user, 13) {
                if self.terminal {
                    self.next_phase()
                }
            } else {
                self.remaining -= 1;
                if self.remaining == 0 {
                    self.next_phase()
                }
            }
            return;
        }
        match self.phase {
            Idle => unreachable!(),
            Setup | Hold => {
                self.remaining -= 1;
                if self.remaining != 0 {
                    self.due = Some(now + half + self.interval(clk, pll));
                    return;
                }
                self.next_phase();
                if self.phase == Hold {
                    return;
                }
            }
            _ => (),
        }
        if self.phase == Finish {
            self.stop(clk);
            *raw |= 2;
            return;
        }
        let v = if self.phase == Raster {
            self.raster(raw)
        } else {
            let (word, dc) = match self.phase {
                Command => (
                    if self.remaining == 1 && bit(self.cfg.user, 31) {
                        self.cfg.cmd >> 16
                    } else {
                        self.cfg.cmd
                    } as u16,
                    30,
                ),
                Dummy => (0, 29),
                Data => {
                    let Some((w, end)) = self.pixel() else {
                        self.due = None;
                        return;
                    };
                    self.terminal = end;
                    (w, 28)
                }
                _ => unreachable!(),
            };
            u32::from(word) | (u32::from(bit(self.cfg.misc, 31) ^ bit(self.cfg.misc, dc)) * DC)
        };
        self.launch(v, now, clk, pll);
        self.pclk = bit(clk, 8);
        self.sample = true;
    }
    pub(super) fn valid(&self, clk: u32, pll: u64) -> bool {
        use Phase::*;
        self.cfg.masked()
            && self.fifo.len() <= 34
            && self.fifo.iter().rev().skip(1).all(|b| !b.1)
            && (!self.running() || self.cfg.supported() && ratio(clk, pll, true).is_some())
            && self.div.rem < 126
            && self.drive < 1 << 20
            && self.target < 1 << 20
            && (0..2).all(|i| {
                self.delayed[i].is_some() == (self.delayed_bits[i] != 0)
                    && self.delayed_bits[i] < 1 << 20
            })
            && (!self.sample || matches!(self.phase, Command | Dummy | Data | Raster))
            && match self.phase {
                Idle => self.due.is_none() && self.remaining == 0,
                Raster => {
                    let [ht, vt, ..] = self.cfg.geometry();
                    self.x < ht && self.y < vt && self.due.is_some()
                }
                Finish => self.remaining == 0 && self.due.is_some(),
                p => {
                    self.remaining != 0
                        && self.remaining
                            <= match p {
                                Setup => 64,
                                Command => 2,
                                Dummy => 4,
                                _ => 8192,
                            }
                        && (self.due.is_some() || p == Data && !self.sample)
                }
            }
    }
}
