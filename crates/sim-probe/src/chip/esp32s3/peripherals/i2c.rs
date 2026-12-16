//! ESP32-S3 external I2C FIFO master. Only the pad input path supplies
//! received data, ACK, clock stretch and evidence of START/STOP.
use super::pads::Signals;
use crate::fabric::digital::Level;
pub(in crate::chip::esp32s3) const BASE: [u64; 2] = [0x60013000, 0x60027000];
pub(in crate::chip::esp32s3) const LINES: [[u8; 2]; 2] = [[89, 90], [91, 92]]; // SCL, SDA
const RX_OVERFLOW: u32 = 1 << 2;
const TX_UNDERFLOW: u32 = 1 << 6;
const TX_OVERFLOW: u32 = 1 << 11;
const RX_UNDERFLOW: u32 = 1 << 12;
const SCL_STATE_TIMEOUT: u32 = 1 << 13;
const MAIN_STATE_TIMEOUT: u32 = 1 << 14;
const DET_START: u32 = 1 << 15;
const END: u32 = 1 << 3;
const BYTE: u32 = 1 << 4;
const ARB: u32 = 1 << 5;
const COMPLETE: u32 = 1 << 7;
const TIMEOUT: u32 = 1 << 8;
const START: u32 = 1 << 9;
const NACK: u32 = 1 << 10;

#[derive(Clone, PartialEq, Default)]
struct Fifo {
    ram: [u8; 32],
    r: u8,
    w: u8,
    len: u8,
}
impl Fifo {
    fn reset(&mut self) {
        self.r = 0;
        self.w = 0;
        self.len = 0;
    }
    fn push(&mut self, v: u8) -> bool {
        if self.len == 32 {
            return false;
        }
        self.ram[self.w as usize] = v;
        self.w = (self.w + 1) & 31;
        self.len += 1;
        true
    }
    fn front(&self) -> Option<u8> {
        (self.len != 0).then(|| self.ram[self.r as usize])
    }
    fn pop(&mut self) -> Option<u8> {
        let v = self.front()?;
        self.r = (self.r + 1) & 31;
        self.len -= 1;
        Some(v)
    }
}
#[derive(Clone, Copy, PartialEq)]
struct Config {
    low: u32,
    ctr: u32,
    to: u32,
    hold: u32,
    sample: u32,
    high: u32,
    start: u32,
    restart: u32,
    stop_hold: u32,
    stop_setup: u32,
    filter: u32,
    addr: u32,
    fifo_addr_cfg: u32,
    state_to: [u32; 2],
    sp: u32,
    stretch: u32,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            low: 0,
            ctr: 0x20b,
            to: 16,
            hold: 0,
            sample: 0,
            high: 0,
            start: 8,
            restart: 8,
            stop_hold: 8,
            stop_setup: 8,
            filter: 0x300,
            addr: 0,
            fifo_addr_cfg: 0,
            state_to: [16; 2],
            sp: 0,
            stretch: 0,
        }
    }
}
// Tracks a rational clock phase in units of 1/B of a virtual quantum.
// No rounding per bit; a gate preserves both fractional and whole cycles.
#[derive(Clone, PartialEq)]
struct Clock {
    reg: u32,
    credit: u64,
}
impl Default for Clock {
    fn default() -> Self {
        Self {
            reg: 1 << 21,
            credit: 0,
        }
    }
}
impl Clock {
    fn ratio(&self) -> (u64, u64) {
        let den = u64::from((self.reg >> 14 & 63).max(1));
        (
            12 * (u64::from(1 + (self.reg & 255)) * den + u64::from(self.reg >> 8 & 63)),
            den,
        )
    }
    fn distance(&self, cycles: u32) -> u64 {
        let (p, b) = self.ratio();
        (u64::from(cycles) * p)
            .saturating_sub(self.credit)
            .div_ceil(b)
    }
    fn elapse(&mut self, q: u64) -> u32 {
        let (p, b) = self.ratio();
        let scaled = self.credit + q * b;
        self.credit = scaled % p;
        (scaled / p) as u32
    }
}
#[derive(Clone, Copy, PartialEq)]
struct Filter {
    raw: Level,
    level: Level,
    remaining: Option<u32>,
}
impl Default for Filter {
    fn default() -> Self {
        Self {
            raw: Level::Floating,
            level: Level::Floating,
            remaining: None,
        }
    }
}
impl Filter {
    fn input(&mut self, v: Level, delay: u32) {
        if self.raw == v && (delay != 0 || self.remaining.is_none()) {
            return;
        }
        self.raw = v;
        if v.as_bool().is_none() || delay == 0 || v == self.level {
            self.level = v;
            self.remaining = None;
        } else {
            self.remaining = Some(delay);
        }
    }
    fn valid(&self) -> Option<bool> {
        if self.remaining.is_some() {
            None
        } else {
            self.level.as_bool()
        }
    }
}
#[derive(Clone, Copy, PartialEq, Debug)]
enum State {
    Idle,
    Paused,
    EndLow,
    RestartHold,
    RestartLow,
    StartBusFree,
    StartReady,
    StartHold,
    LowHold,
    Raise,
    WaitHigh,
    Sample,
    Fall,
    StopLow,
    StopRaise,
    StopHigh,
    StopRelease,
    StopSeen,
    StopHold,
}

#[derive(Clone, Default, PartialEq)]
struct Slave {
    enabled: bool,
    receiving_address: bool,
    finished: bool,
    selected: bool,
    reading: bool,
    bits: u8,
    shift: u8,
    stretch: Option<u8>,
}
#[derive(Clone, PartialEq)]
pub(in crate::chip::esp32s3) struct I2cMaster {
    slave: Slave,
    shadow: Config,
    cfg: Config,
    clock: Clock,
    tx: Fifo,
    rx: Fifo,
    fifo_conf: u32,
    cmd: [u32; 8],
    queue: [u32; 8],
    slot: usize,
    raw: u32,
    ena: u32,
    date: u32,
    state: State,
    remaining: Option<u32>,
    timeout: Option<u32>,
    pins: [Filter; 2],
    release: [bool; 2],
    owns_bus: bool,
    bus_busy: bool,
    condition_seen: bool,
    state_timeout: [Option<u32>; 2],
    resp: bool,
    auto_stop: bool,
    address_byte: bool,
    byte: u8,
    bytes: u8,
    bit: u8,
    // Preserve the electrical evidence even when timeout subsequently releases the bus.
    pub(in crate::chip::esp32s3) fault_lines: Option<[Level; 2]>,
}
impl Default for I2cMaster {
    fn default() -> Self {
        Self {
            slave: Default::default(),
            shadow: Config::default(),
            cfg: Config::default(),
            clock: Clock::default(),
            tx: Fifo::default(),
            rx: Fifo::default(),
            fifo_conf: 0x408b,
            cmd: [0; 8],
            queue: [0; 8],
            slot: 0,
            raw: 0,
            ena: 0,
            date: 0x20070201,
            state: State::Idle,
            remaining: None,
            timeout: None,
            pins: [Filter::default(); 2],
            release: [true; 2],
            owns_bus: false,
            bus_busy: false,
            condition_seen: false,
            state_timeout: [None; 2],
            resp: false,
            auto_stop: false,
            address_byte: false,
            byte: 0,
            bytes: 0,
            bit: 0,
            fault_lines: None,
        }
    }
}
impl I2cMaster {
    fn active(&self) -> bool {
        !matches!(self.state, State::Idle | State::Paused)
    }
    pub(in crate::chip::esp32s3) fn drives_matrix(&self) -> bool {
        self.cfg.ctr & 16 != 0 || self.slave.enabled
    }
    pub fn outputs(&self, i: usize, s: &mut Signals) {
        if !self.drives_matrix() {
            return;
        }
        for (n, &sig) in LINES[i].iter().enumerate() {
            let release = self.release[n];
            let force = self.cfg.ctr & (1 << (1 - n)) != 0;
            let pull_down = force && self.cfg.sp & (1 << (6 + n)) != 0;
            s.set(sig, release && !pull_down, force || !release);
        }
    }
    fn flags(&self) -> u32 {
        let protect = self.fifo_conf & (1 << 14) != 0;
        self.raw
            | u32::from(protect && u32::from(self.rx.len) > self.fifo_conf & 31)
            | u32::from(protect && u32::from(self.tx.len) < (self.fifo_conf >> 5 & 31)) << 1
    }
    pub fn irq(&self) -> bool {
        self.flags() & self.ena != 0
    }
    fn opcode(&self) -> u32 {
        self.queue[self.slot] >> 11 & 7
    }
    fn reading(&self) -> bool {
        self.opcode() == 3
    }
    fn fsm_states(&self) -> [u32; 2] {
        let main = if !self.owns_bus {
            0
        } else if self.address_byte {
            if self.bit == 8 {
                2
            } else {
                1
            }
        } else if self.reading() {
            if self.bit == 8 {
                5
            } else {
                3
            }
        } else if self.bit == 8 {
            6
        } else {
            4
        };
        let scl = match self.state {
            State::Idle => 0,
            State::StartReady
            | State::StartHold
            | State::StartBusFree
            | State::RestartLow
            | State::RestartHold => 1,
            State::Fall => 2,
            State::LowHold | State::Raise | State::EndLow | State::Paused => 3,
            State::WaitHigh => 4,
            State::Sample => 5,
            _ => 6,
        };
        [scl, main]
    }
    fn status(&self) -> u32 {
        let [scl, main] = self.fsm_states();
        (u32::from(self.slave.stretch.unwrap_or(3)) << 14)
            | u32::from(self.slave.reading) << 1
            | u32::from(self.slave.selected) << 5
            | u32::from(self.resp)
            | u32::from(self.raw & ARB != 0) << 3
            | u32::from(self.bus_busy) << 4
            | u32::from(self.rx.len) << 8
            | u32::from(self.tx.len) << 18
            | main << 24
            | scl << 28
    }
    pub fn peek(&self, off: u32) -> Option<u32> {
        let c = &self.shadow;
        Some(match off {
            0 => c.low,
            4 => c.ctr,
            8 => self.status(),
            0x0c => c.to,
            0x10 => c.addr,
            0x14 => {
                u32::from(self.rx.r)
                    | u32::from(self.rx.w) << 5
                    | u32::from(self.tx.r) << 10
                    | u32::from(self.tx.w) << 15
            }
            0x18 => self.fifo_conf | c.fifo_addr_cfg,
            0x1c => u32::from(self.rx.front().unwrap_or(0)),
            0x20 => self.flags(),
            0x24 => 0,
            0x28 => self.ena,
            0x2c => self.ena & self.flags(),
            0x30 => c.hold,
            0x34 => c.sample,
            0x38 => c.high,
            0x40 => c.start,
            0x44 => c.restart,
            0x48 => c.stop_hold,
            0x4c => c.stop_setup,
            0x50 => c.filter,
            0x54 => self.clock.reg,
            0x58..=0x74 => self.cmd[((off - 0x58) / 4) as usize],
            0x78 | 0x7c => c.state_to[((off - 0x78) / 4) as usize],
            0x80 => c.sp,
            0x84 => c.stretch,
            0xf8 => self.date,
            0x100..=0x17c => u32::from(self.tx.ram[((off - 0x100) / 4) as usize]),
            0x180..=0x1fc => u32::from(self.rx.ram[((off - 0x180) / 4) as usize]),
            _ => return None,
        })
    }
    pub fn read(&mut self, off: u32) -> Option<u32> {
        if off != 0x1c {
            return self.peek(off);
        }
        Some(self.rx.pop().map_or_else(
            || {
                self.raw |= RX_UNDERFLOW;
                0
            },
            u32::from,
        ))
    }
    pub fn write(&mut self, off: u32, v: u32) -> Result<(), &'static str> {
        let c = &mut self.shadow;
        match off {
            0 => c.low = v & 511,
            4 => {
                c.ctr = v & 0x73df;
                if v & (1 << 11) != 0 {
                    self.cfg = *c;
                    let slave = self.cfg.ctr & 16 == 0;
                    if slave != self.slave.enabled {
                        self.slave = Slave {
                            enabled: slave,
                            ..Default::default()
                        };
                        self.release = [true; 2];
                    }
                }
                if v & (1 << 10) != 0 {
                    self.idle();
                }
                if v & 32 != 0 {
                    self.start()?;
                }
            }
            0x0c => c.to = v & 63,
            0x10 => c.addr = v & 0x80007fff,
            0x18 => {
                self.fifo_conf = v & 0x77ff;
                c.fifo_addr_cfg = v & (1 << 11);
                if v & (1 << 12) != 0 {
                    self.rx.reset();
                }
                if v & (1 << 13) != 0 {
                    self.tx.reset();
                }
            }
            0x1c => {
                if !self.tx.push(v as u8) {
                    self.raw |= TX_OVERFLOW;
                }
            }
            0x20 | 0x24 => self.raw &= !v,
            0x28 => self.ena = v & 0x3ffff,
            0x30 => c.hold = v & 511,
            0x34 => c.sample = v & 511,
            0x38 => c.high = v & 0xffff,
            0x40 => c.start = v & 511,
            0x44 => c.restart = v & 511,
            0x48 => c.stop_hold = v & 511,
            0x4c => c.stop_setup = v & 511,
            0x50 => c.filter = v & 1023,
            0x54 => {
                let reg = v & 0x3fffff;
                if self.active() && reg & 0x1fffff != self.clock.reg & 0x1fffff {
                    return Err("I2C divider changed during transfer");
                }
                if reg & 0x1fffff != self.clock.reg & 0x1fffff {
                    self.clock.credit = 0;
                }
                self.clock.reg = reg;
            }
            0x58..=0x74 => self.cmd[((off - 0x58) / 4) as usize] = v & 0x3fff,
            0x78 | 0x7c => c.state_to[((off - 0x78) / 4) as usize] = v & 31,
            0x80 if v & 1 != 0 => return Err("unsupported I2C bus-clear pulse generator"),
            0x80 => c.sp = v & 0xff,
            0x84 => {
                c.stretch = v & 0x37ff;
                if v & (1 << 11) != 0 && self.slave.stretch.take().is_some() {
                    if self.slave.reading {
                        self.slave_tx_byte();
                    }
                    self.release[0] = true;
                }
            }
            0xf8 => self.date = v,
            0x100..=0x17c => self.tx.ram[((off - 0x100) / 4) as usize] = v as u8,
            _ => return Err("unknown or read-only I2C register"),
        }
        Ok(())
    }
    fn idle(&mut self) {
        self.state = State::Idle;
        self.remaining = None;
        self.timeout = None;
        self.state_timeout = [None; 2];
        self.release = [true; 2];
        self.owns_bus = false;
        self.auto_stop = false;
    }
    fn start(&mut self) -> Result<(), &'static str> {
        if self.active() {
            return Err("I2C command engine busy");
        }
        if self.cfg.ctr & 16 == 0 || self.fifo_conf & (1 << 10) != 0 {
            return Err("unsupported I2C slave or non-FIFO mode");
        }
        if self.cfg.ctr & 4 != 0 {
            return Err("unsupported I2C low-phase sampling");
        }
        if self.clock.reg & (3 << 20) != 1 << 21 {
            return Err("I2C requires active XTAL clock");
        }
        if self.clock.reg >> 8 & 63 != 0 && self.clock.reg >> 14 & 63 == 0 {
            return Err("invalid I2C fractional divider");
        }
        let mut terminated = false;
        for &c in &self.cmd {
            match c >> 11 & 7 {
                2 | 4 => {
                    terminated = true;
                    break;
                }
                6 => (),
                1 | 3 if c & 255 != 0 => (),
                _ => return Err("invalid I2C command or byte count"),
            }
        }
        if !terminated {
            return Err("unterminated I2C command list");
        }
        self.queue = self.cmd;
        self.slot = 0;
        self.auto_stop = false;
        self.fault_lines = None;
        self.reset_timeout();
        self.command();
        self.update_state_timers(None);
        Ok(())
    }
    fn update_state_timers(&mut self, old: Option<[u32; 2]>) {
        let new = self.fsm_states();
        for (i, state) in new.into_iter().enumerate() {
            if !self.active() {
                self.state_timeout[i] = None;
            } else if old.is_none_or(|old| old[i] != state) {
                self.state_timeout[i] = Some(1 << self.cfg.state_to[i]);
            }
        }
    }
    fn reset_timeout(&mut self) {
        self.timeout = (self.cfg.to & 32 != 0).then(|| 1u32 << (self.cfg.to & 31));
    }
    fn schedule(&mut self, state: State, ticks: u32) {
        self.state = state;
        self.remaining = Some(ticks);
    }
    fn done(&mut self) {
        self.cmd[self.slot] |= 1 << 31;
    }
    fn next_slot(&mut self) {
        self.done();
        self.slot += 1;
        self.command();
    }
    fn command(&mut self) {
        match self.opcode() {
            6 => {
                if self.owns_bus {
                    self.schedule(State::RestartHold, self.hold());
                } else {
                    self.release = [true; 2];
                    self.schedule(State::StartBusFree, 0);
                }
            }
            1 | 3 => {
                self.bytes = self.queue[self.slot] as u8;
                self.load_byte();
            }
            2 => self.begin_stop(),
            4 => {
                self.release[0] = false;
                self.schedule(State::EndLow, 0);
            }
            _ => unreachable!(),
        }
    }
    fn load_byte(&mut self) {
        self.bit = 0;
        self.byte = 0;
        if !self.reading() {
            let Some(v) = self.tx.pop() else {
                self.raw |= TX_UNDERFLOW;
                self.auto_stop = true;
                self.begin_stop();
                return;
            };
            self.byte = v;
        }
        self.release[0] = false;
        self.schedule(State::LowHold, self.hold());
    }
    fn hold(&self) -> u32 {
        (1 + self.cfg.hold).min(1 + self.cfg.low)
    }
    fn high(&self) -> u32 {
        (self.cfg.high & 511) + (self.cfg.high >> 9) + 2
    }
    fn sample_at(&self) -> u32 {
        (self.cfg.sample + 1).min(self.high())
    }
    fn begin_stop(&mut self) {
        self.release[0] = false;
        self.schedule(State::StopLow, self.hold());
    }
    fn bit_value(&self) -> bool {
        if self.bit == 8 {
            return !self.reading() || self.queue[self.slot] & (1 << 10) != 0;
        }
        self.reading()
            || self.byte
                & (1 << if self.cfg.ctr & 64 != 0 {
                    self.bit
                } else {
                    7 - self.bit
                })
                != 0
    }

    pub fn clocked(&self) -> bool {
        self.drives_matrix() && self.clock.reg & (3 << 20) == 1 << 21
    }
    pub fn distance(&self) -> Option<u64> {
        if !self.clocked() {
            return None;
        }
        [
            self.remaining,
            self.timeout,
            self.state_timeout[0],
            self.state_timeout[1],
            self.pins[0].remaining,
            self.pins[1].remaining,
        ]
        .into_iter()
        .flatten()
        .min()
        .map(|t| self.clock.distance(t))
    }
    pub fn elapse(&mut self, q: u64) {
        let t = self.clock.elapse(q);
        for n in [&mut self.remaining, &mut self.timeout]
            .into_iter()
            .chain(&mut self.state_timeout)
            .chain(self.pins.iter_mut().map(|p| &mut p.remaining))
            .flatten()
        {
            *n -= t;
        }
    }
    fn levels(&self) -> [Option<bool>; 2] {
        self.pins.map(|p| p.valid())
    }
    pub fn inputs(&mut self, levels: [Level; 2]) {
        let old = self.pins.map(|p| p.level);
        for (i, p) in self.pins.iter_mut().enumerate() {
            let shift = if i == 0 { 0 } else { 4 };
            let delay = if self.cfg.filter & (256 << i) != 0 {
                self.cfg.filter >> shift & 15
            } else {
                0
            };
            p.input(levels[i], delay);
        }
        self.observe_inputs(old);
    }
    fn slave_tx_byte(&mut self) {
        self.slave.shift = self.tx.pop().unwrap_or(0xff);
        self.release[1] = self.slave.shift & 0x80 != 0;
    }
    fn slave_stretch(&mut self, cause: u8) {
        self.slave.stretch = Some(cause);
        self.release[0] = false;
        self.raw |= 1 << 16;
    }
    // Sample on SCL rising edges; change drive only while SCL is low.
    // The ninth clock is ACK, with direction reversed relative to the byte.
    fn slave_edge(&mut self, old: [Level; 2], clk: Level, sda: Level) {
        if old[0] == Level::High && clk == Level::High && old[1] != sda {
            if old[1] == Level::High && sda == Level::Low {
                self.slave.receiving_address = true;
                self.slave.finished = false;
                self.slave.selected = false;
                self.slave.bits = 0;
                self.slave.shift = 0;
                self.slave.reading = false;
            } else if old[1] == Level::Low && sda == Level::High {
                if self.slave.selected {
                    self.raw |= COMPLETE;
                }
                self.slave.selected = false;
                self.slave.receiving_address = false;
                self.release = [true; 2];
            }
            return;
        }
        let s = &mut self.slave;
        if s.finished || !s.receiving_address && !s.selected {
            return;
        }
        if old[0] == Level::Low && clk == Level::High {
            let Some(data) = sda.as_bool() else { return };
            if s.bits < 8 && (s.receiving_address || !s.reading) {
                s.shift = (s.shift << 1) | u8::from(data);
            } else if s.bits == 8 && s.reading && !s.receiving_address {
                self.resp = data;
            }
            s.bits = (s.bits + 1).min(9);
        } else if old[0] == Level::High && clk == Level::Low {
            if s.bits == 8 {
                if s.receiving_address {
                    s.selected = self.cfg.addr >> 31 == 0
                        && u32::from(s.shift >> 1) == self.cfg.addr & 0x7fff;
                    s.reading = s.selected && s.shift & 1 != 0;
                } else if !s.reading && !self.rx.push(s.shift) {
                    self.raw |= RX_OVERFLOW;
                }
                self.release[1] = !s.selected
                    || (s.reading && !s.receiving_address)
                    || self.cfg.stretch & 0x3000 == 0x3000;
            } else if s.bits == 9 {
                let address = s.receiving_address;
                s.receiving_address = false;
                s.bits = 0;
                self.release[1] = true;
                if s.selected && s.reading {
                    if !address && self.resp {
                        s.finished = true;
                        return;
                    }
                    if self.cfg.stretch & 1024 != 0 && (address || self.tx.len == 0) {
                        self.slave_stretch(u8::from(!address));
                    } else {
                        self.slave_tx_byte();
                    }
                } else if s.selected && self.rx.len == 32 && self.cfg.stretch & 1024 != 0 {
                    self.slave_stretch(2);
                }
            } else if s.selected && s.reading && !s.receiving_address {
                self.release[1] = s.shift & (0x80 >> s.bits) != 0;
            }
        }
    }
    fn observe_inputs(&mut self, old: [Level; 2]) {
        let [clk, sda] = self.pins.map(|p| p.level);
        if self.slave.enabled {
            self.slave_edge(old, clk, sda);
        }
        if self.active() && clk != old[0] && clk.as_bool().is_some() {
            self.reset_timeout();
        }
        if clk == Level::High && old[0] == clk {
            match (old[1], sda) {
                (Level::High, Level::Low) => {
                    self.bus_busy = true;
                    self.raw |= DET_START;
                    self.condition_seen = self.state == State::StartHold;
                }
                (Level::Low, Level::High) => {
                    self.bus_busy = false;
                    self.condition_seen = self.state == State::StopSeen;
                }
                _ => (),
            }
        }
        if self.remaining.is_none() && self.active() {
            if self.ready() {
                self.remaining = Some(0);
            } else {
                self.wait_on_wire();
            }
        }
    }
    fn ready(&self) -> bool {
        let [clk, sda] = self.levels();
        match self.state {
            State::EndLow
            | State::RestartHold
            | State::LowHold
            | State::Raise
            | State::StopLow
            | State::StopRaise => clk == Some(false),
            State::RestartLow => clk == Some(false) && sda == Some(true),
            State::StartBusFree | State::StartReady => {
                clk == Some(true) && sda == Some(true) && (self.owns_bus || !self.bus_busy)
            }
            State::StopSeen => self.condition_seen && [clk, sda] == [Some(true); 2],
            State::StartHold => self.condition_seen && clk == Some(true) && sda == Some(false),
            State::StopRelease => clk == Some(true) && sda == Some(false),
            State::WaitHigh | State::StopHigh => clk == Some(true),
            State::Sample => clk == Some(true) && sda.is_some(),
            _ => true,
        }
    }
    fn wait_on_wire(&mut self) {
        self.remaining = None;
        let raw = self.pins.map(|p| p.raw);
        // Ordinary filter settling is not an electrical fault.
        if self.pins.iter().all(|p| p.remaining.is_none())
            || raw.iter().any(|v| v.as_bool().is_none())
        {
            self.fault_lines = Some(raw);
        }
    }
    pub fn event(&mut self) {
        let old = self.pins.map(|p| p.level);
        for p in &mut self.pins {
            if p.remaining == Some(0) {
                p.remaining = None;
                p.level = p.raw;
            }
        }
        self.observe_inputs(old);
        if !self.active() {
            return;
        }
        let expired = (u32::from(self.timeout == Some(0)) * TIMEOUT)
            | (u32::from(self.state_timeout[0] == Some(0)) * SCL_STATE_TIMEOUT)
            | (u32::from(self.state_timeout[1] == Some(0)) * MAIN_STATE_TIMEOUT);
        if expired != 0 {
            self.fault_lines = Some(self.pins.map(|p| p.raw));
            self.raw |= expired;
            self.idle();
            return;
        }
        if self.remaining != Some(0) {
            return;
        }
        if !self.ready() {
            self.wait_on_wire();
            return;
        }
        let old_state = self.fsm_states();
        match self.state {
            State::RestartHold => {
                self.release[1] = true;
                self.schedule(State::RestartLow, self.cfg.low + 1 - self.hold());
            }
            State::RestartLow => {
                self.release[0] = true;
                self.schedule(State::StartBusFree, 0);
            }
            State::StartBusFree => self.schedule(State::StartReady, self.cfg.restart + 1),
            State::StartReady => {
                self.condition_seen = false;
                self.release[1] = false;
                self.schedule(State::StartHold, self.cfg.start + 1);
            }
            State::StartHold => {
                self.owns_bus = true;
                self.address_byte = true;
                self.raw |= START;
                self.release[0] = false;
                self.next_slot();
            }
            State::LowHold => {
                self.release[1] = self.bit_value();
                self.schedule(State::Raise, self.cfg.low + 1 - self.hold());
            }
            State::Raise => {
                self.release[0] = true;
                self.schedule(State::WaitHigh, 0);
            }
            State::WaitHigh => self.schedule(State::Sample, self.sample_at()),
            State::Sample => {
                let data = self.levels()[1].unwrap();
                // WRITE drives the data bits; READ drives only the ninth bit.
                // A target pulling a released WRITE ACK low is never arbitration loss.
                let master_bit = self.reading() == (self.bit == 8);
                if master_bit && self.release[1] != data && self.cfg.ctr & 512 != 0 {
                    self.raw |= ARB;
                    self.fault_lines = Some(self.pins.map(|p| p.raw));
                    self.idle();
                    return;
                }
                if !master_bit && self.bit == 8 {
                    self.resp = data;
                    if self.queue[self.slot] & 256 != 0
                        && data != (self.queue[self.slot] & 512 != 0)
                    {
                        self.raw |= NACK;
                        self.auto_stop = true;
                    }
                } else if !master_bit {
                    self.byte |= u8::from(data)
                        << if self.cfg.ctr & 128 != 0 {
                            self.bit
                        } else {
                            7 - self.bit
                        };
                }
                self.schedule(State::Fall, self.high() - self.sample_at());
            }
            State::Fall => {
                self.release[0] = false;
                if self.bit != 8 {
                    self.bit += 1;
                    self.schedule(State::LowHold, self.hold());
                } else {
                    self.raw |= BYTE;
                    self.address_byte = false;
                    if self.auto_stop {
                        self.begin_stop();
                    } else {
                        if self.reading() && !self.rx.push(self.byte) {
                            self.raw |= RX_OVERFLOW;
                        }
                        self.bytes -= 1;
                        if self.bytes == 0 {
                            self.next_slot();
                        } else {
                            self.load_byte();
                        }
                    }
                }
            }
            State::EndLow => {
                self.state = State::Paused;
                self.remaining = None;
                self.timeout = None;
                self.done();
                self.raw |= END;
            }
            State::StopLow => {
                self.release[1] = false;
                self.schedule(State::StopRaise, self.cfg.low + 1 - self.hold());
                // SCL is released only after the remaining low interval.
            }
            State::StopRaise => {
                self.release[0] = true;
                self.schedule(State::StopHigh, 0);
            }
            State::StopHigh => self.schedule(State::StopRelease, self.cfg.stop_setup + 1),
            State::StopRelease => {
                self.condition_seen = false;
                self.release[1] = true;
                self.schedule(State::StopSeen, 0);
            }
            State::StopSeen => self.schedule(State::StopHold, self.cfg.stop_hold + 1),
            State::StopHold => {
                if !self.auto_stop {
                    self.done();
                }
                self.raw |= COMPLETE;
                self.idle();
            }
            State::Paused | State::Idle => unreachable!(),
        }
        self.update_state_timers(Some(old_state));
    }
}
