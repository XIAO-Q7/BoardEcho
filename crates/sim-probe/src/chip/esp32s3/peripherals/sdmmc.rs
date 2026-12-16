//! ESP32-S3 DesignWare SD host. Time is measured in 480 MHz simulator quanta.
mod card;
mod idmac;
mod registers;
use crate::chip::esp32s3::memprot::Pms;
use card::{Card, Payload, Reply};
pub use card::{CardAction, Profile};
use icicle_vm::cpu::mem::Mmu;
use idmac::Idmac;
use registers::{index, latch};
use std::collections::VecDeque;
pub(in crate::chip::esp32s3) const BASE: u64 = 0x60028000;
const DONE: u32 = 4;
const OVER: u32 = 8;
const RTO: u32 = 256;
const HLE: u32 = 4096;
const ACD: u32 = 16384;
#[derive(Clone, PartialEq)]
struct Command {
    cmd: u32,
    arg: u32,
    bytes: u32,
    block: u32,
    slot: usize,
    epoch: u64,
    k: u64,
    phase: u8,
    timeout: u64,
    time: u64,
    reply: Option<Reply>,
}
#[derive(Clone, PartialEq)]
struct Data {
    payload: Payload,
    slot: usize,
    epoch: u64,
    write: bool,
    multi: bool,
    auto: bool,
    dma: bool,
    limit: u32,
    block: u32,
    width: u8,
    k: u64,
    stage: Box<[u8; 512]>,
    phase: u8,
    time: Option<u64>,
}
#[derive(Clone, PartialEq)]
pub(in crate::chip::esp32s3) struct Sdmmc {
    apb: u64,
    regs: [u32; 70],
    live: [u32; 3],
    reset: [u64; 4],
    resp: [u32; 4],
    raw: u32,
    response_idx: u8,
    fifo: VecDeque<(u32, u8)>,
    id: Idmac,
    cmd: Option<Command>,
    data: Option<Data>,
    host: u32,
    wire: u32,
    cards: [Option<Box<Card>>; 2],
    epoch: [u64; 2],
    pub sockets: u8,
    pub pll: bool,
    pub cd: u8,
    pub wp: u8,
    stable: u8,
    debounce: Option<u64>,
    pub routes: [(bool, u8); 2],
}
impl Default for Sdmmc {
    fn default() -> Self {
        let mut regs = [0; 70];
        for off in (0..=0x110).step_by(4).chain([0x800]) {
            if let Some((_, v)) = latch(off) {
                regs[index(off)] = v
            }
        }
        Self {
            apb: 6,
            regs,
            live: [0; 3],
            reset: [0; 4],
            resp: [0; 4],
            raw: 0,
            response_idx: 0,
            fifo: Default::default(),
            id: Default::default(),
            cmd: None,
            data: None,
            host: 0,
            wire: 0,
            cards: Default::default(),
            epoch: [0; 2],
            sockets: 0,
            pll: true,
            cd: 3,
            wp: 0,
            stable: 3,
            debounce: None,
            routes: [(false, 0); 2],
        }
    }
}
impl Sdmmc {
    fn reg(&self, o: u32) -> u32 {
        self.regs[index(o)]
    }
    fn h(&self) -> u64 {
        let c = self.reg(0x800);
        (if c & (1 << 23) != 0 { 3 } else { 12 }) * u64::from(1 + ((c >> 17) & 15))
    }
    fn period(&self, s: usize) -> u64 {
        let m = self.live[0] >> (8 * (self.live[1] >> (s * 2) & 3)) & 255;
        self.h() * u64::from((2 * m).max(1))
    }
    pub fn module_reset(&mut self) {
        let old = std::mem::take(self);
        self.cards = old.cards;
        self.sockets = old.sockets;
        self.epoch = old.epoch;
        self.cd = old.cd;
        self.stable = old.cd;
        self.wp = old.wp;
        self.routes = old.routes;
    }
    pub fn contact(&self, s: usize) -> (bool, bool) {
        (
            self.cards[s].is_none(),
            self.cards[s].as_ref().is_some_and(|c| c.wp),
        )
    }
    pub fn contacts(&mut self, cd: u8, wp: u8) {
        if cd != self.cd {
            self.cd = cd;
            self.debounce = (cd != self.stable).then(|| u64::from(self.reg(0x64).max(1)) * self.h())
        }
        self.wp = wp;
    }
    pub fn card(&mut self, s: usize, a: CardAction) -> Result<(), String> {
        if s > 1 || self.sockets & (1 << s) == 0 {
            return Err("no SD socket".into());
        }
        match a {
            CardAction::Attach {
                profile,
                capacity_mib,
                write_protected,
            } => {
                if self.cards[s].is_some() || !matches!(capacity_mib, 32 | 64) {
                    return Err("invalid SD insertion".into());
                }
                if self.epoch[s] >= (1 << 53) - 1 {
                    return Err("SD insertion epoch exhausted".into());
                }
                self.epoch[s] += 1;
                self.cards[s] = Some(Box::new(Card::new(profile, capacity_mib, write_protected)));
            }
            CardAction::Detach => {
                self.cards[s].take().ok_or("empty SD socket")?;
                if let Some(c) = self
                    .cmd
                    .as_mut()
                    .filter(|c| c.slot == s && c.phase == 2 && c.reply.is_some())
                {
                    let elapsed = c.k * if c.cmd & 128 != 0 { 138 } else { 50 } - c.time;
                    c.reply = None;
                    c.time = c.timeout.saturating_sub(elapsed).max(1);
                }
                if self.data.as_ref().is_some_and(|d| d.slot == s) {
                    self.abort_data(512 | OVER)
                }
            }
            CardAction::SetWriteProtect(v) => {
                self.cards[s].as_mut().ok_or("empty SD socket")?.wp = v
            }
        }
        Ok(())
    }
    pub fn irq(&self) -> bool {
        self.reg(0) & 16 != 0 && self.raw & self.reg(0x24) != 0
            || self.reg(0x90) & self.id.status & 0x320 != 0
    }
    pub fn peek(&self, o: u32) -> Option<u32> {
        if o & 3 != 0 {
            return None;
        }
        if latch(o).is_some() {
            return Some(self.reg(o));
        }
        Some(match o {
            0x30..=0x3c => self.resp[((o - 0x30) / 4) as usize],
            0x40 => self.raw & self.reg(0x24),
            0x44 => self.raw,
            0x48 => {
                let n = self.fifo.len() as u32;
                let s = ((self.reg(0x2c) >> 16) & 1) as usize;
                u32::from(n > (self.reg(0x4c) >> 16 & 2047))
                    | u32::from(n <= self.reg(0x4c) & 4095) << 1
                    | u32::from(n == 0) << 2
                    | u32::from(n == 32) << 3
                    | u32::from(self.cmd.as_ref().map_or(0u8, |c| {
                        let clocks = c.time.div_ceil(c.k);
                        match c.phase {
                            0 => 2,
                            1 => match clocks {
                                49.. => 1,
                                48 => 2,
                                47 => 3,
                                9..=46 => 4,
                                2..=8 => 5,
                                _ => 6,
                            },
                            _ if c.reply.is_none() => 7,
                            _ => {
                                let response = if c.cmd & 128 != 0 { 136 } else { 48 };
                                match clocks {
                                    n if n > response => 7,
                                    n if n == response => 9,
                                    n if n > response - 7 => 10,
                                    9.. => 11,
                                    2..=8 => 12,
                                    _ => 13,
                                }
                            }
                        }
                    })) << 4
                    | u32::from(self.cards[s].as_ref().is_some_and(|c| c.busy != 0)) << 9
                    | u32::from(self.data.is_some()) << 10
                    | u32::from(self.response_idx) << 11
                    | n << 17
            }
            0x50 => self.cd.into(),
            0x54 => self.wp.into(),
            0x5c => self.wire,
            0x60 => self.host,
            0x6c => 0x5432270a,
            0x70 => 0x03444cc3,
            0x84 => 0,
            0x8c => self.id.status | self.id.code << 10 | u32::from(self.id.state) << 13,
            0x94 => self.id.desc,
            0x98 => self.id.buf,
            0x200 => self.fifo.front().map_or(0, |v| v.0),
            _ => return None,
        })
    }
    pub fn pop(&mut self, apb: u64) -> u32 {
        if self.data.as_ref().is_some_and(|d| d.dma || d.write) {
            self.raw |= 2048;
            return 0;
        }
        if let Some((v, n)) = self.fifo.pop_front() {
            self.host = self.host.saturating_add(n.into());
            self.wake(apb);
            v
        } else {
            self.raw |= 2048;
            0
        }
    }
    fn wake(&mut self, apb: u64) {
        if let Some(d) = &mut self.data {
            if d.phase == 5
                && (if d.write {
                    !self.fifo.is_empty()
                } else {
                    self.fifo.len() < 32
                })
            {
                d.phase = 1;
                d.time = Some(d.k * 32 / u64::from(d.width))
            }
            if ((self.id.state == 4 && self.fifo.len() < 32)
                || (self.id.state == 5 && !self.fifo.is_empty()))
                && self.id.due.is_none()
            {
                self.id.due = Some(apb)
            }
        }
    }
    fn stop_dma(&mut self) {
        self.id.state = 0;
        self.id.error_close = None;
        self.id.due = None
    }
    fn abort_data(&mut self, cause: u32) {
        self.raw |= cause;
        if cause != 0 && matches!(self.id.state, 4..=8) {
            // The held descriptor is valid and owned; report its error by a separate write grant.
            self.id.error_close =
                Some(self.id.state == 4 || self.id.state == 6 || self.id.direction);
            self.id.state = 8;
            self.id.due = Some(self.apb);
            self.id.status |= 32;
        } else {
            self.stop_dma()
        }
        self.data = None;
        self.fifo.clear()
    }
    pub fn write(&mut self, o: u32, v: u32, apb: u64) -> bool {
        self.apb = apb;
        if o & 3 != 0 {
            return false;
        }
        if self.reg(0x2c) >> 31 != 0 && matches!(o, 8 | 12 | 16 | 20 | 24 | 28 | 32 | 40 | 44) {
            self.raw |= HLE;
            return true;
        }
        if o == 0x2c && v >> 31 != 0 && self.cmd.is_some() {
            self.raw |= HLE;
            return true;
        }
        if let Some((mask, _)) = latch(o) {
            self.regs[index(o)] = v & mask
        }
        match o {
            0 => {
                if v & 1 != 0 {
                    self.cmd = None;
                    self.regs[index(0x2c)] &= 0x7fffffff;
                    self.abort_data(0);
                    self.reset[0] = 2 * apb + 2 * self.h()
                }
                if v & 2 != 0 {
                    self.fifo.clear();
                    self.reset[1] = 2 * apb + 2 * self.h()
                }
                if v & 4 != 0 {
                    self.stop_dma();
                    self.reset[2] = 2 * apb
                }
                for i in 0..3 {
                    if self.reset[i] != 0 {
                        self.regs[0] |= 1 << i
                    }
                }
            }
            0x2c if v >> 31 != 0 => {
                let s = ((v >> 16) & 31) as usize;
                self.cmd = Some(Command {
                    cmd: v,
                    arg: self.reg(0x28),
                    bytes: self.reg(0x20),
                    block: self.reg(0x1c),
                    slot: s,
                    epoch: *self.epoch.get(s).unwrap_or(&0),
                    k: self.period(s.min(1)),
                    phase: 0,
                    timeout: u64::from((self.reg(20) & 255).max(1)) * self.period(s.min(1)),
                    time: self.h(),
                    reply: None,
                });
            }
            0x44 => self.raw &= !v,
            0x80 if v & 1 != 0 => {
                self.id = Default::default();
                self.reset[3] = apb
            }
            0x80 => {
                if self.reset[3] != 0 {
                    self.regs[index(0x80)] |= 1
                }
            }
            0x84 => self.id.poll(apb),
            0x8c => {
                self.id.status &= !v;
                if v & 4 != 0 {
                    self.id.code = 0
                }
            }
            0x200 => {
                if self.fifo.len() == 32
                    || self
                        .data
                        .as_ref()
                        .is_some_and(|d| d.dma || !d.write || self.host >= d.limit)
                {
                    self.raw |= 2048
                } else {
                    self.fifo.push_back((v, 4));
                    self.host = self.host.saturating_add(4);
                    self.wake(apb)
                }
            }
            _ => {
                if self.peek(o).is_none() {
                    return false;
                }
            }
        }
        self.id.summary(self.reg(0x90));
        true
    }
}
mod observe;
mod timing;
