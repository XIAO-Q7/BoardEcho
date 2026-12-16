use super::{
    device::Reply,
    dma::{span, Bus},
    UsbOtg, ENABLE,
};
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(super) enum Phase {
    #[default]
    Idle,
    Start,
    Bitmap,
    Descriptor,
    Pointer,
    Packet,
    Read,
    Wire,
    Write,
    Writeback,
    Retire,
    Complete,
    Halt,
    Park,
}
#[derive(Clone, PartialEq, Default)]
pub(super) struct Channel {
    pub ctl: u32,
    pub int: u32,
    pub mask: u32,
    pub size: u32,
    pub dma: u32,
    pub cursor: u32,
    pub phase: Phase,
    mode: u8,
    chars: u32,
    list: u32,
    count: u8,
    frame_base: u32,
    frame_log: u8,
    index: u8,
    desc: u32,
    remaining: u32,
    ptr: u32,
    pid: u8,
    token: u8,
    packet: Vec<u8>,
    offset: usize,
    cap: usize,
    last_frame: Option<u16>,
    short: bool,
}
impl Channel {
    fn mps(&self) -> usize {
        (self.chars & 2047) as usize
    }
    fn kind(&self) -> u32 {
        self.chars >> 18 & 3
    }
    fn ep(&self) -> u8 {
        (self.chars >> 11 & 15) as u8
    }
    fn addr(&self) -> u8 {
        (self.chars >> 22 & 127) as u8
    }
    fn stop(&mut self, reason: u32) {
        self.ctl &= !(3 << 30);
        self.int |= reason;
        self.phase = Phase::Idle;
        self.packet.clear()
    }
    pub(super) fn active(&self) -> bool {
        !matches!(self.phase, Phase::Idle | Phase::Park)
    }
    pub fn observation(&self) -> crate::adapters::json::JsonValue {
        use crate::adapters::json::{obj, JsonValue as V};
        let n = |x: u32| V::Uint(x.into());
        obj([
            (
                "phase",
                V::String(format!("{:?}", self.phase).to_ascii_lowercase()),
            ),
            ("qtd_base", n(self.list)),
            ("index", n(self.index.into())),
            ("remaining", n(self.remaining)),
            ("cursor", n(self.cursor)),
            ("raw", n(self.int)),
            ("mask", n(self.mask)),
        ])
    }
    pub fn valid(&self) -> bool {
        let data = matches!(
            self.phase,
            Phase::Read | Phase::Wire | Phase::Write | Phase::Complete
        );
        (!data
            || self.cap == self.mps().min(self.remaining as usize)
                && self.packet.len() <= self.cap
                && (self.mode == 0 || span(self.ptr, self.remaining)))
            && (!matches!(
                self.phase,
                Phase::Pointer | Phase::Writeback | Phase::Retire
            ) || self.mode == 2
                && self
                    .list
                    .checked_add(u32::from(self.index) * 8)
                    .is_some_and(|p| span(p, 8)))
            && self.int < 0x4000
            && self.mask < 0x4000
            && self.mode <= 2
            && self.list & 511 == 0
            && self.token < 3
            && self.chars & 0x10000 == 0
            && self.last_frame.is_none_or(|f| f < 0x4000)
            && (!self.active()
                || self.phase == Phase::Halt
                || ((1..=64).contains(&self.mps())
                    && self.kind() != 1
                    && (self.mode != 2
                        || (1..=64).contains(&self.count) && self.index < self.count)))
            && (!matches!(self.phase, Phase::Wire | Phase::Complete | Phase::Write)
                || self.token == 2
                || self.packet.len() == self.cap)
            && (self.phase != Phase::Read
                || self.offset == self.packet.len() && self.offset < self.cap)
            && (self.phase != Phase::Write
                || self.offset < self.packet.len() && self.packet.len() <= self.cap)
            && self.frame_log < 4
            && self.index < 64
            && self.pid <= 3
            && self.offset <= 64
            && self.cap <= 64
            && self.packet.len() <= 64
            && self.remaining <= 0x1ffff
            && (!self.active() || self.ctl & ENABLE != 0)
            && (!matches!(self.phase, Phase::Read | Phase::Write | Phase::Writeback)
                || self.mode == 0
                || span(self.ptr, self.remaining))
    }
}
impl UsbOtg {
    pub(super) fn channel_control(&mut self, i: usize, v: u32) {
        let c = &mut self.ch[i];
        let active = c.ctl & ENABLE != 0;
        if active && v >> 30 == 3 {
            c.phase = Phase::Halt;
            c.ctl |= 1 << 30;
            if self.worker == Some(i as u8) {
                self.work_due = Some(1)
            }
            return;
        }
        if active {
            return;
        }
        c.ctl = v & 0xfffeffff;
        if v & ENABLE == 0 {
            return;
        }
        c.chars = c.ctl;
        c.desc = 0;
        c.frame_base = self.flb;
        c.frame_log = (self.hcfg >> 24 & 3) as u8;
        c.mode = if self.ahb & 32 == 0 {
            0
        } else if self.hcfg & (1 << 23) != 0 {
            2
        } else {
            1
        };
        c.count = ((c.size >> 8 & 255) + 1).min(255) as u8;
        c.index = ((c.dma >> 3) & 63) as u8;
        c.list = c.dma & !511;
        c.pid = (c.size >> 29 & 3) as u8;
        c.last_frame = None;
        c.packet.clear();
        c.offset = 0;
        c.cap = 0;
        c.short = false;
        if !self.host
            || self.port & 4 == 0
            || c.kind() == 1
            || c.chars & (1 << 17) != 0
            || !(1..=64).contains(&c.mps())
            || c.size & ENABLE != 0
            || !self.layout(true)
        {
            self.ch[i].stop(6);
            return;
        }
        let c = &mut self.ch[i];
        if c.mode == 2 && (c.count > 64 || c.index >= c.count || c.dma & 7 != 0) {
            c.stop(1 << 11);
            return;
        }
        c.phase = Phase::Start;
    }
    pub(super) fn schedule(&mut self, apb: u64) {
        if self.worker.is_some() || self.rst_due.is_some() {
            return;
        }
        for periodic in [true, false] {
            for off in 0..8 {
                let i = (self.turn as usize + off) % 8;
                let c = &mut self.ch[i];
                if !c.active() || (c.kind() == 3) != periodic {
                    continue;
                }
                if c.phase != Phase::Halt {
                    if self.sof_guard.is_some()
                        || self.sof.is_none()
                        || self.pcgc & 3 != 0
                        || !self.pll
                        || self.wrap & 0x400008 == 8
                        || c.last_frame == Some(self.frame)
                    {
                        continue;
                    }
                    if periodic {
                        if c.mode == 2 {
                            if self.hcfg & (1 << 26) == 0 {
                                continue;
                            }
                            if matches!(c.phase, Phase::Start | Phase::Packet) {
                                c.phase = Phase::Bitmap
                            }
                        } else if self.frame & 1 != (c.chars >> 29 & 1) as u16 {
                            continue;
                        }
                    }
                }
                self.worker = Some(i as u8);
                self.work_due = Some(apb);
                self.turn = (i as u8 + 1) % 8;
                return;
            }
        }
    }
    pub fn grant_due(&self, q: u64) -> bool {
        self.work_due == Some(q)
            && self.work_running()
            && self.worker.is_some_and(|i| {
                matches!(
                    self.ch[i as usize].phase,
                    Phase::Bitmap
                        | Phase::Descriptor
                        | Phase::Pointer
                        | Phase::Read
                        | Phase::Write
                        | Phase::Writeback
                )
            })
            || self.dev.due == Some(q) && self.dev.grant_due()
    }
    pub fn transfer_active(&self) -> bool {
        self.worker.is_some() || self.dev.busy()
    }
    pub(super) fn host_edge(&mut self, bus: &mut Bus<'_>, apb: u64) {
        use Phase::*;
        let i = self.worker.unwrap() as usize;
        let c = &mut self.ch[i];
        let mut again = true;
        let mut delay = apb;
        let result = (|| -> Result<(), ()> {
            match c.phase {
                Halt => c.stop(2),
                Bitmap => {
                    let slot = u32::from(self.frame) % (8 << c.frame_log);
                    if c.frame_base & 511 != 0 {
                        return Err(());
                    }
                    let mask = bus.word(c.frame_base.checked_add(4 * slot).ok_or(())?, None)?;
                    if mask & (1 << i) == 0 {
                        c.last_frame = Some(self.frame);
                        again = false;
                        c.phase = if c.desc & ENABLE != 0 { Packet } else { Start }
                    } else {
                        c.phase = if c.desc & ENABLE != 0 { Packet } else { Start }
                    }
                }
                Start => {
                    if c.mode == 2 {
                        c.phase = Descriptor
                    } else {
                        c.remaining = c.size & 65535;
                        c.ptr = c.dma;
                        c.cursor = c.ptr;
                        c.token = if c.chars & (1 << 15) != 0 {
                            2
                        } else if c.pid == 3 {
                            0
                        } else {
                            1
                        };
                        if c.token == 0 {
                            c.pid = 0
                        }
                        if c.mode == 1
                            && c.remaining != 0
                            && (c.ptr & 3 != 0 || !span(c.ptr, c.remaining))
                        {
                            return Err(());
                        }
                        c.phase = Packet
                    }
                }
                Descriptor => {
                    c.desc = bus.word(c.list + 8 * u32::from(c.index), None)?;
                    if c.desc & ENABLE == 0 {
                        c.stop(1 << 11)
                    } else if c.desc & (1 << 23) != 0 && c.chars & (1 << 15) != 0 {
                        c.stop(6)
                    } else {
                        c.remaining = c.desc & 0x1ffff;
                        c.phase = Pointer
                    }
                }
                Pointer => {
                    c.ptr = bus.word(c.list + 8 * u32::from(c.index) + 4, None)?;
                    c.cursor = c.ptr;
                    c.token = if c.chars & (1 << 15) != 0 {
                        2
                    } else if c.desc & (1 << 24) != 0 {
                        0
                    } else {
                        1
                    };
                    if c.remaining != 0 && (c.ptr & 3 != 0 || !span(c.ptr, c.remaining))
                        || c.token == 0 && (c.remaining != 8 || c.ep() != 0)
                    {
                        return Err(());
                    }
                    if c.token == 0 {
                        c.pid = 0
                    }
                    c.phase = Packet
                }
                Packet => {
                    c.cap = (c.remaining as usize).min(c.mps());
                    c.offset = 0;
                    c.packet.clear();
                    let (data, n) = if c.token == 2 {
                        self.peer.preview(c.addr(), c.ep(), c.cap)
                    } else {
                        (true, c.cap)
                    };
                    let wire = if data {
                        (93 + 8 * n as u64) * 40
                    } else {
                        56 * 40
                    };
                    if self.sof.unwrap_or(0) <= wire + apb * 18 {
                        c.last_frame = Some(self.frame);
                        again = false
                    } else if c.token != 2 && c.cap > 0 && c.mode != 0 {
                        c.phase = Read
                    } else {
                        if c.token != 2 && c.cap > 0 {
                            let q = &mut self.tx[i];
                            if q.len() < c.cap.div_ceil(4) {
                                c.last_frame = Some(self.frame);
                                again = false;
                                return Ok(());
                            }
                            for w in q.iter().take(c.cap.div_ceil(4)) {
                                c.packet.extend(w.to_le_bytes())
                            }
                            c.packet.truncate(c.cap)
                        }
                        c.phase = Wire;
                        delay = wire
                    }
                }
                Read => {
                    let n = (c.cap - c.offset).min(4 - ((c.ptr as usize + c.offset) & 3));
                    let mut b = [0; 4];
                    bus.beat(c.ptr + c.offset as u32, &mut b[..n], false)?;
                    c.packet.extend(&b[..n]);
                    c.offset += n;
                    if c.offset == c.cap {
                        c.phase = Wire;
                        delay = (93 + 8 * c.cap as u64) * 40
                    }
                }
                Wire => {
                    #[cfg(test)]
                    crate::chip::esp32s3::p8_idle_controls::work(65);
                    if c.mode == 0 && c.token != 2 && self.tx[i].len() < c.cap.div_ceil(4) {
                        return Err(());
                    }
                    if c.mode == 0
                        && c.token == 2
                        && (self.rx.len() + c.cap.div_ceil(4) > self.rx_size.min(256) as usize
                            || self.status.len() > 254)
                    {
                        c.phase = Packet;
                        c.last_frame = Some(self.frame);
                        again = false;
                        return Ok(());
                    }
                    match self
                        .peer
                        .packet(c.token, c.addr(), c.ep(), c.pid, &c.packet, c.cap)
                    {
                        Reply::Nak => {
                            c.phase = Packet;
                            c.last_frame = Some(self.frame);
                            again = false
                        }
                        Reply::Stall => c.stop(10),
                        Reply::Toggle => c.stop(2 | 1 << 10),
                        Reply::Ack(b) => {
                            if c.token == 2 {
                                c.packet = b;
                                if c.mode == 0 {
                                    if self.rx.len() + c.packet.len().div_ceil(4)
                                        > self.rx_size as usize
                                        || self.status.len() >= 255
                                    {
                                        return Err(());
                                    }
                                    self.status.push_back(
                                        i as u32
                                            | (c.packet.len() as u32) << 4
                                            | u32::from(c.pid) << 15
                                            | 2 << 17,
                                    );
                                    for chunk in c.packet.chunks(4) {
                                        let mut w = [0; 4];
                                        w[..chunk.len()].copy_from_slice(chunk);
                                        self.rx.push_back(u32::from_le_bytes(w))
                                    }
                                }
                            } else if c.mode == 0 {
                                self.tx[i].drain(..c.cap.div_ceil(4));
                            }
                            c.short = c.token == 2 && c.packet.len() < c.mps();
                            c.offset = 0;
                            c.phase = if c.token == 2 && c.mode != 0 && !c.packet.is_empty() {
                                Write
                            } else {
                                Complete
                            };
                        }
                    }
                }
                Write => {
                    let n = (c.packet.len() - c.offset).min(4 - ((c.ptr as usize + c.offset) & 3));
                    bus.beat(
                        c.ptr + c.offset as u32,
                        &mut c.packet[c.offset..c.offset + n],
                        true,
                    )?;
                    c.offset += n;
                    if c.offset == c.packet.len() {
                        c.phase = Complete
                    }
                }
                Complete => {
                    let n = c.packet.len() as u32;
                    c.remaining -= n;
                    c.ptr = c.ptr.checked_add(n).ok_or(())?;
                    c.cursor = c.ptr;
                    c.pid ^= 2;
                    c.size = (c.size & !(3 << 29)) | u32::from(c.pid) << 29;
                    if c.mode != 2 {
                        let pkts = (c.size >> 19 & 127).saturating_sub(1);
                        c.size = (c.size & !0x03f8ffff) | c.remaining | pkts << 19;
                        if c.mode == 1 {
                            c.dma = c.ptr
                        }
                    }
                    if c.remaining == 0 || c.short {
                        if c.mode == 2 {
                            c.phase = Writeback
                        } else {
                            if c.mode == 0 && c.token == 2 {
                                self.status.push_back(i as u32 | 3 << 17)
                            }
                            c.stop(3)
                        }
                    } else {
                        c.phase = Packet;
                        again = false;
                        if c.kind() == 3 {
                            c.last_frame = Some(self.frame)
                        }
                    }
                }
                Writeback => {
                    let w = (c.desc & !0xb001ffff) | c.remaining;
                    bus.word(c.list + 8 * u32::from(c.index), Some(w))?;
                    c.index = (c.index + 1) % c.count;
                    c.dma = c.list + u32::from(c.index) * 8;
                    c.phase = Retire;
                }
                Retire => {
                    if c.desc & (1 << 25) != 0 || c.short {
                        c.int |= 1
                    }
                    if c.desc & (1 << 26) != 0 {
                        c.stop(2)
                    } else if c.kind() == 3 && c.short {
                        c.phase = Park
                    } else {
                        c.phase = Start;
                        if c.kind() == 3 {
                            c.last_frame = Some(self.frame)
                        }
                    }
                    c.desc = 0;
                    again = false
                }
                Idle | Park => again = false,
            }
            Ok(())
        })();
        if result.is_err() {
            let addr = match c.phase {
                Bitmap => c.frame_base,
                Descriptor | Writeback => c.list + 8 * u32::from(c.index),
                Pointer => c.ptr,
                _ => c.ptr.saturating_add(c.offset as u32),
            };
            self.fault = Some((addr, matches!(c.phase, Write | Writeback), c.phase));
            c.stop(if matches!(c.phase, Bitmap | Descriptor) {
                1 << 11
            } else {
                6
            })
        }
        if again && c.active() {
            self.work_due = Some(delay.max(1))
        } else {
            self.worker = None;
            self.work_due = None
        }
    }
}

#[cfg(test)]
impl Channel {
    pub fn corrupt(&mut self, i: usize) {
        match i {
            0 => self.list = 4,
            1 => self.index = 64,
            2 => self.pid = 4,
            3 => self.remaining = 0,
            _ => self.ptr = u32::MAX,
        }
    }
}
