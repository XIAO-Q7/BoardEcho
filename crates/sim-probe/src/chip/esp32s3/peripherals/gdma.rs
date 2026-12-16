//! Internal AHB GDMA. A slot grants at most one descriptor fetch, byte access
//! or DW0 writeback. Endpoint handshakes never access guest memory.
use super::{
    gdma_bus::{Bus, Diagnostic, Fault, Memory, Reject},
    interrupt_matrix,
};
use crate::chip::esp32s3::{canonical, extmem, within, D1, END_D};
use icicle_vm::cpu::mem::perm;
use std::collections::VecDeque;

pub(in crate::chip::esp32s3) const BASE: u64 = 0x6003_f000;
pub(in crate::chip::esp32s3) fn endpoint(request: u32) -> bool {
    matches!(request, 0..=8)
}
const SLOT: u64 = 6;
const CAP: usize = 24 + 128 + 16;
const OWNER: u32 = 1 << 31;
const EOF: u32 = 1 << 30;

const EXT: u32 = extmem::D as u32;
fn external(addr: u32) -> bool {
    (EXT..EXT + 0x2000000).contains(&addr)
}
fn descriptor(addr: u32) -> bool {
    addr & 3 == 0 && within(addr, 12, D1, END_D)
}
#[derive(Clone, Copy, PartialEq, Default)]
enum Phase {
    #[default]
    Park,
    Armed,
    Fetch(u32),
    Restart,
    Data,
    Writeback,
    Drain,
    Tail,
    Fault,
}
#[derive(Clone, Copy, Default, PartialEq)]
struct Byte {
    data: u8,
    eof: bool,
}
#[derive(Clone, Default, PartialEq)]
struct Channel {
    conf: [u32; 2],
    raw: u32,
    ena: u32,
    link: u32,
    pri: u8,
    request: u8,
    phase: Phase,
    dw: u32,
    buffer: u32,
    next: u32,
    current: u32,
    previous: u32,
    eof_addr: u32,
    before_eof: u32,
    used: u16,
    limit: u16,
    eof: bool,
    fifo: VecDeque<Byte>,
    // TX holds unread snapshot bytes; RX holds accepted but uncommitted bytes.
    stage: VecDeque<u8>,
    block: u8,
}
impl Channel {
    fn new(tx: bool) -> Self {
        Self {
            conf: if tx { [8, 0] } else { [0, 12] },
            link: u32::from(!tx) << 20,
            request: 63,
            ..Self::default()
        }
    }
    fn parked(&self) -> bool {
        matches!(
            self.phase,
            Phase::Park | Phase::Armed | Phase::Tail | Phase::Fault
        )
    }
    fn stop(&mut self) {
        self.phase = Phase::Park;
        self.fifo.clear();
        self.stage.clear();
    }
    fn fifo_status(&self, tx: bool) -> u32 {
        // Compact queue; the oldest bytes occupy the endpoint-facing level first.
        let n = self.fifo.len() as u32;
        let (l1, l2, l3) = if tx {
            (
                n.saturating_sub(144),
                n.saturating_sub(16).min(128),
                n.min(16),
            )
        } else {
            (
                n.min(24),
                n.saturating_sub(24).min(128),
                n.saturating_sub(152),
            )
        };
        let shift = u32::from(!tx);
        u32::from(l1 == 24)
            | u32::from(l1 == 0) << 1
            | u32::from(l2 == 128) << 2
            | u32::from(l2 == 0) << 3
            | u32::from(l3 == 16) << 4
            | u32::from(l3 == 0) << 5
            | l1 << 6
            | (l2 & 127) << (11 + shift)
            | l3 << (18 + shift)
            | ((15u32 << l3.min(4)) & 15) << (23 + shift)
    }
    fn peek(&self, off: u32, tx: bool) -> Option<u32> {
        let prefetch = match self.phase {
            Phase::Fetch(a) => a,
            _ => self.next,
        };
        Some(match off {
            0 | 4 => self.conf[(off / 4) as usize],
            8 => self.raw,
            12 => self.ena & self.raw,
            16 => self.ena,
            20 => 0,
            24 => self.fifo_status(tx),
            32 => self.link | u32::from(self.parked()) << (24 - u32::from(tx)),
            36 => {
                (if prefetch == 0 {
                    self.current
                } else {
                    prefetch
                }) & 0x3ffff
            }
            40 => self.eof_addr,
            44 => self.before_eof,
            48 => prefetch,
            52 => self.current,
            56 => self.previous,
            60 => 0xf00,
            68 => self.pri.into(),
            72 => self.request.into(),
            _ => return None,
        })
    }
    fn write(&mut self, off: u32, v: u32, tx: bool) -> Result<(), &'static str> {
        let shift = u32::from(!tx);
        let mask = if tx { 255 } else { 1023 };
        match off {
            0 if v & !(if tx { 0x3d } else { 0x1d }) == 0 => {
                if v & 1 != 0 {
                    self.stop();
                    self.raw = 0;
                    self.current = 0;
                    self.previous = 0;
                    self.next = 0;
                    self.eof_addr = 0;
                    self.before_eof = 0;
                    self.used = 0;
                    self.limit = 0;
                }
                self.conf[0] = v;
            }
            4 if v & !(if tx { 0x7000 } else { 0x7fff }) == 0 && (v >> 13) & 3 != 3 => {
                self.conf[1] = v
            }
            8 | 20 => self.raw &= !(v & mask),
            16 => self.ena = v & mask,
            32 => {
                let cmd = (v >> (20 + shift)) & 7;
                if cmd.count_ones() > 1 || cmd != 0 && self.conf[0] & 1 != 0 {
                    return Err("invalid GDMA link command");
                }
                if cmd != 0 && self.phase == Phase::Fault {
                    return Err("faulted GDMA channel requires reset");
                }
                if cmd == 4 && self.current == 0 {
                    return Err("no GDMA descriptor to restart");
                }
                self.link = v & ((1 << (20 + shift)) - 1);
                match cmd {
                    1 => self.stop(),
                    2 => {
                        self.stop();
                        self.previous = 0;
                        self.current = 0;
                        self.next = 0;
                        self.phase = if !tx && self.request == 6 {
                            Phase::Armed
                        } else {
                            Phase::Fetch(0x3fc00000 | (v & 0xfffff))
                        };
                    }
                    4 => {
                        self.fifo.clear();
                        self.stage.clear();
                        self.phase = Phase::Restart;
                    }
                    _ => (),
                }
            }
            60 if v == 0xf00 => (),
            68 if v < 16 => self.pri = v as u8,
            72 if (endpoint(v) || v == 63) => self.request = v as u8,
            28 => return Err("manual GDMA FIFO access unsupported"),
            _ => return Err("unknown, read-only or unsupported GDMA field"),
        }
        Ok(())
    }
    fn more(&mut self) {
        self.phase = if self.next == 0 {
            Phase::Tail
        } else {
            Phase::Fetch(self.next)
        };
    }
    fn output_eof(&mut self) {
        self.raw |= 2;
        self.eof_addr = self.current;
        self.before_eof = self.previous;
    }
    fn drained(&mut self) {
        if self.eof && self.conf[0] & 8 != 0 {
            self.output_eof();
        }
        if self.next == 0 {
            self.raw |= 8;
        }
        self.more();
    }
    fn can_transmit(&self) -> bool {
        !self.fifo.is_empty() && (self.fifo.len() != 1 || self.phase != Phase::Writeback)
    }
    fn pop(&mut self) -> Option<Byte> {
        if !self.can_transmit() {
            return None;
        }
        let byte = self.fifo.pop_front()?;
        if self.fifo.is_empty() && self.phase == Phase::Drain {
            self.drained();
        }
        Some(byte)
    }
    fn can_receive(&self) -> bool {
        self.phase == Phase::Data
            && self.fifo.len() < CAP
            && usize::from(self.used) + self.fifo.len() < usize::from(self.limit)
            && !self.fifo.back().is_some_and(|b| b.eof)
    }
    fn push(&mut self, byte: Byte) {
        self.fifo.push_back(byte);
        if self.fifo.len() as u32 >= self.conf[1] & 4095 {
            self.raw |= 1 << 5;
        }
    }
    fn ready(&self, tx: bool) -> bool {
        endpoint(self.request.into())
            && match self.phase {
                Phase::Fetch(_) | Phase::Writeback | Phase::Restart => true,
                Phase::Data => {
                    if tx {
                        self.fifo.len() < CAP
                    } else {
                        !self.fifo.is_empty()
                    }
                }
                _ => false,
            }
    }
    fn beat(&mut self, bus: &mut Bus<'_, '_>, tx: bool) -> Result<(), Fault> {
        match self.phase {
            Phase::Restart => {
                bus.check(self.current + 8, 4, false)?;
                self.next = bus.word(self.current + 8)?;
                self.more();
            }
            Phase::Fetch(a) => {
                if !descriptor(a) {
                    return Err(Fault::Descriptor);
                }
                bus.check(a, 12, false)?;
                let dw = bus.word(a)?;
                if self.conf[1] & 4096 != 0 && dw & OWNER == 0 {
                    return Err(Fault::Descriptor);
                }
                let buf = bus.word(a + 4)?;
                let size = dw & 4095;
                let len = if tx { (dw >> 12) & 4095 } else { size };
                let block = 16 << ((self.conf[1] >> 13) & 3);
                let next = bus.word(a + 8)?;
                if next != 0 && !descriptor(next)
                    || len > size
                    || !(within(buf, size.max(1), D1, END_D)
                        || within(buf, size.max(1), EXT, EXT + 0x2000000))
                    || !tx && external(buf) && (size | buf) & (block - 1) != 0
                    || !tx && self.conf[0] & 8 != 0 && (size | buf) & 3 != 0
                {
                    return Err(Fault::Descriptor);
                }
                self.previous = self.current;
                self.current = a;
                self.next = next;
                self.block = block as u8;
                self.dw = dw;
                self.buffer = buf;
                self.limit = len as u16;
                self.used = 0;
                self.eof = tx && dw & EOF != 0;
                self.phase = if len == 0 {
                    Phase::Writeback
                } else {
                    Phase::Data
                };
            }
            Phase::Data => {
                let a = self.buffer + u32::from(self.used);
                let ext = external(a);
                if !ext {
                    bus.check(a, 1, !tx)?;
                }
                let last = self.used + 1 == self.limit;
                if tx {
                    let data = if ext {
                        if self.stage.is_empty() {
                            let n = (u32::from(self.block) - (a % u32::from(self.block)))
                                .min(u32::from(self.limit - self.used))
                                as usize;
                            let mut bytes = [0; 64];
                            bus.block(a, &mut bytes[..n], false)?;
                            self.stage.extend(&bytes[..n]);
                        }
                        self.stage.pop_front().unwrap()
                    } else {
                        bus.memory
                            .mem
                            .read_u8(a.into(), perm::READ)
                            .map_err(|_| Fault::Descriptor)?
                    };
                    self.fifo.push_back(Byte {
                        data,
                        eof: last && self.eof,
                    });
                } else {
                    let byte = self.fifo.pop_front().unwrap();
                    if ext {
                        self.stage.push_back(byte.data);
                        let n = self.stage.len();
                        if n == usize::from(self.block) || byte.eof || last {
                            let mut bytes = [0; 64];
                            for (i, b) in self.stage.drain(..).enumerate() {
                                bytes[i] = b
                            }
                            bus.block(
                                a + 1 - n as u32,
                                &mut bytes[..usize::from(self.block)],
                                true,
                            )?;
                        }
                    } else {
                        bus.memory
                            .mem
                            .write(a.into(), [byte.data], perm::WRITE)
                            .map_err(|_| Fault::Descriptor)?;
                    }
                    self.eof = byte.eof;
                }
                self.used += 1;
                if last || !tx && self.eof {
                    self.phase = Phase::Writeback;
                }
            }
            Phase::Writeback => {
                if !tx || self.conf[0] & 4 != 0 {
                    bus.check(self.current, 4, true)?;
                    let dw = if tx {
                        self.dw & !OWNER
                    } else {
                        (self.dw
                            & !(OWNER
                                | EOF
                                | 0xfff000
                                | if self.request == 2 { 1 << 28 } else { 0 }))
                            | u32::from(self.used) << 12
                            | u32::from(self.eof) << 30
                    };
                    bus.memory
                        .mem
                        .write(self.current.into(), dw.to_le_bytes(), perm::WRITE)
                        .map_err(|_| Fault::Descriptor)?;
                }
                self.raw |= 1;
                if tx {
                    if self.eof && self.conf[0] & 8 == 0 {
                        self.output_eof();
                    }
                    self.phase = Phase::Drain;
                    if self.fifo.is_empty() {
                        self.drained();
                    }
                } else {
                    if self.eof {
                        self.raw |= 2;
                        self.eof_addr = self.current;
                    }
                    self.more();
                }
            }
            _ => unreachable!(),
        }
        Ok(())
    }
}
#[derive(Clone, Copy, PartialEq)]
pub(in crate::chip::esp32s3) enum Availability {
    Ready,
    Waiting,
    Exhausted,
}

#[derive(Clone, Copy)]
pub(in crate::chip::esp32s3) struct TxWindow {
    pub desc: u32,
    pub start: u32,
    pub len: u32,
    pub slots: u64,
    pub handoffs: u32,
}
impl TxWindow {
    // All non-SRAM operands (notably a PSRAM cache eviction or device MMIO)
    // settle. For SRAM, only a write to either alias of a live span matters.
    pub fn orders(self, addr: u32, n: u32, kind: u32) -> bool {
        if kind == 20 {
            return false;
        }
        let Some(x) = canonical(addr, n) else {
            return true;
        };
        let overlaps = |b, len| canonical(b, len).is_some_and(|lo| x < lo + len && lo < x + n);
        kind == 29 && (overlaps(self.desc, 12) || overlaps(self.start, self.len))
    }
}
#[derive(Clone, PartialEq)]
pub(in crate::chip::esp32s3) struct Gdma {
    channels: [Channel; 10],
    // ENA and PERI_SEL summaries keep idle IRQ and grant queries independent
    // of channel payload size. Only an MMIO write changes either summary.
    enabled_channels: u16,
    routed_channels: u16,
    audio_channels: u16,
    adc_channels: u16,
    crypto_channels: u16,
    lcd_channels: u16,
    uhci_channels: u16,
    // Runnable channels, including flow control for crypto endpoints.
    scheduled_channels: u16,
    cursor: usize,
    remaining: u64,
    misc: u32,
    reject: Reject,
    pub(in crate::chip::esp32s3) diagnostic: Option<Diagnostic>,
}
impl Default for Gdma {
    fn default() -> Self {
        Self {
            channels: std::array::from_fn(|i| Channel::new(i >= 5)),
            enabled_channels: 0,
            routed_channels: 0,
            audio_channels: 0,
            adc_channels: 0,
            crypto_channels: 0,
            lcd_channels: 0,
            uhci_channels: 0,
            scheduled_channels: 0,
            cursor: 0,
            remaining: SLOT,
            misc: 0,
            reject: Default::default(),
            diagnostic: None,
        }
    }
}
impl Gdma {
    pub(in crate::chip::esp32s3) fn valid(&self, now: u64) -> bool {
        let reject = &self.reject;
        self.diagnostic.as_ref().is_none_or(|d| d.valid(now))
            && self.misc & !0x17 == 0
            && self.enabled_channels >> 10 == 0
            && self.routed_channels >> 10 == 0
            && self.lcd_channels >> 10 == 0
            && self.uhci_channels >> 10 == 0
            && self.crypto_channels >> 10 == 0
            && self.scheduled_channels >> 10 == 0
            && self.adc_channels >> 5 == 0
            && self.audio_channels & !self.routed_channels == 0
            && self.cursor < 10
            && if reject.raw {
                external(reject.addr)
                    && matches!(reject.status & 3, 1 | 2)
                    && (reject.status >> 2 & 15) < 5
                    && endpoint(reject.status >> 6)
                    && (reject.status >> 6 != 7 || reject.status & 3 == 1)
            } else {
                reject.addr == 0 && reject.status == 0
            }
            && (1..=SLOT).contains(&self.remaining)
            && self.channels.iter().enumerate().all(|(i, c)| {
                let staged = c.stage.len();
                ((self.enabled_channels >> i) & 1 != 0) == (c.ena != 0)
                    && ((self.routed_channels >> i) & 1 != 0) == (endpoint(c.request.into()))
                    && ((self.adc_channels >> i) & 1 != 0) == (c.request == 8)
                    && ((self.scheduled_channels >> i) & 1 != 0) == self.scheduled(i, c)
                    && ((self.lcd_channels >> i) & 1 != 0) == (c.request == 5)
                    && ((self.uhci_channels >> i) & 1 != 0) == (c.request == 2)
                    && ((self.crypto_channels >> i) & 1 != 0) == matches!(c.request, 6 | 7)
                    && (c.phase != Phase::Armed
                        || i < 5
                            && c.request == 6
                            && c.current == 0
                            && c.next == 0
                            && c.fifo.is_empty()
                            && c.stage.is_empty())
                    && ((self.audio_channels >> i) & 1 != 0) == matches!(c.request, 3 | 4)
                    && c.fifo.len() <= CAP
                    && c.conf[0] & !(if i >= 5 { 0x3d } else { 0x1d }) == 0
                    && c.conf[1] & !(if i >= 5 { 0x7000 } else { 0x7fff }) == 0
                    && (c.raw | c.ena) & !(if i >= 5 { 255 } else { 1023 }) == 0
                    && c.link >> (if i >= 5 { 20 } else { 21 }) == 0
                    && c.conf[1] >> 13 < 3
                    && (endpoint(c.request.into()) || c.request == 63)
                    && self.route_legal(i, c.request)
                    && (i >= 5 || c.fifo.iter().rev().skip(1).all(|b| !b.eof))
                    && (c.fifo.is_empty()
                        || matches!(c.phase, Phase::Data | Phase::Writeback | Phase::Drain))
                    && (i >= 5 || c.phase != Phase::Writeback || c.fifo.is_empty())
                    && (i >= 5 || c.phase != Phase::Data || !c.eof)
                    && (i < 5
                        || c.fifo
                            .iter()
                            .rev()
                            .enumerate()
                            .all(|(n, b)| b.eof == (n == 0 && c.used == c.limit && c.eof)))
                    && (i >= 5 || usize::from(c.used) + c.fifo.len() <= usize::from(c.limit))
                    && c.pri < 16
                    && (c.phase != Phase::Restart || descriptor(c.current))
                    && c.used <= c.limit
                    && c.limit <= 4095
                    && (staged == 0
                        || c.phase == Phase::Data
                            && external(c.buffer)
                            && matches!(c.block, 16 | 32 | 64)
                            && staged < usize::from(c.block)
                            && if i >= 5 {
                                staged <= usize::from(c.limit - c.used)
                            } else {
                                staged == usize::from(c.used % c.block as u16)
                            })
                    && (!matches!(c.phase, Phase::Data | Phase::Writeback | Phase::Drain)
                        || descriptor(c.current)
                            && (c.next == 0 || descriptor(c.next))
                            && (i < 5 || c.eof == (c.dw & EOF != 0))
                            && (i >= 5 || c.phase != Phase::Drain)
                            && c.limit
                                == if i >= 5 {
                                    (c.dw >> 12 & 4095) as u16
                                } else {
                                    (c.dw & 4095) as u16
                                }
                            && u32::from(c.limit) <= c.dw & 4095
                            && (c.phase != Phase::Drain || !c.fifo.is_empty() && c.used == c.limit)
                            && (c.phase != Phase::Writeback || c.used == c.limit || i < 5 && c.eof)
                            && (c.phase != Phase::Data || c.used < c.limit)
                            && matches!(c.block, 16 | 32 | 64)
                            && (within(c.buffer, u32::from(c.limit).max(1), D1, END_D)
                                || within(
                                    c.buffer,
                                    u32::from(c.limit).max(1),
                                    EXT,
                                    EXT + 0x2000000,
                                )))
            })
    }
    /// Post-fetch witness: values latched by the bus master, independent of subsequent descriptor edits.
    #[cfg(test)]
    pub(in crate::chip::esp32s3) fn descriptor_witness(
        &self,
        n: usize,
        tx: bool,
    ) -> (u32, u32, u16) {
        let c = &self.channels[n + 5 * usize::from(tx)];
        (c.current, c.buffer, c.used)
    }
    #[cfg(test)]
    pub(in crate::chip::esp32s3) fn corrupt_audio_fifo(&mut self, tx: bool) {
        let n = 5 * usize::from(tx);
        self.write(72 + 96 * u32::from(tx), 4).unwrap();
        let c = &mut self.channels[n];
        c.phase = Phase::Data;
        c.current = D1;
        c.dw = 8 | 4 << 12;
        c.buffer = D1 + 256;
        c.used = 1;
        c.limit = if tx { 4 } else { 8 };
        c.block = 16;
        // A TX tag before the final byte, or a queued RX byte after a tag.
        c.fifo.push_back(Byte {
            data: 23,
            eof: true,
        });
        if !tx {
            c.fifo.push_back(Byte {
                data: 42,
                eof: false,
            });
        }
    }
    #[cfg(test)]
    pub(in crate::chip::esp32s3) fn corrupt_audio_route(&mut self, other: bool) {
        self.channels[0].request = if other { 10 } else { 3 };
        if !other {
            self.channels[1].request = 3;
            self.audio_channels = 3;
            self.routed_channels = 3;
        }
    }
    #[cfg(test)]
    pub(in crate::chip::esp32s3) fn corrupt_stage(&mut self) {
        self.channels[0].stage.push_back(1);
    }
    fn decode(off: u32) -> Option<(usize, u32)> {
        let n = off / 0xc0;
        (n < 5 && off & 3 == 0).then(|| ((n + 5 * ((off % 0xc0) / 0x60)) as usize, off % 0x60))
    }
    pub(in crate::chip::esp32s3) fn peek(&self, off: u32) -> Option<u32> {
        match off {
            0x3f4 => return Some(self.reject.addr),
            0x3f8 => return Some(self.reject.status),
            0x3fc => return Some(self.reject.raw.into()),
            0x400 => return Some((self.reject.raw && self.reject.ena).into()),
            0x404 => return Some(self.reject.ena.into()),
            0x408 => return Some(0),
            _ => (),
        }
        if off == 0x3c8 {
            return Some(self.misc);
        }
        let (i, r) = Self::decode(off)?;
        self.channels[i].peek(r, i >= 5)
    }
    pub(in crate::chip::esp32s3) fn write(&mut self, off: u32, v: u32) -> Result<(), &'static str> {
        match off {
            0x3fc | 0x408 => {
                if v & 1 != 0 {
                    self.reject.raw = false;
                    self.reject.status = 0;
                    self.reject.addr = 0;
                }
                return Ok(());
            }
            0x404 => {
                self.reject.ena = v & 1 != 0;
                return Ok(());
            }
            _ => (),
        }
        if off == 0x3c8 {
            if v & !0x17 != 0 {
                return Err("unsupported GDMA arbitration mode");
            }
            if v & 1 != 0 {
                for c in &mut self.channels {
                    c.stop();
                }
                self.scheduled_channels = 0;
                self.remaining = SLOT;
            }
            let released = self.misc & !v & 1 != 0;
            self.misc = v;
            if released {
                // A link may have been programmed while the arbiter was held.
                for i in 0..self.channels.len() {
                    self.refresh_channel(i);
                }
            }
            return Ok(());
        }
        let (i, r) = Self::decode(off).ok_or("unknown GDMA register")?;
        let rx = i % 5;
        let m2m = if i < 5 && r == 0 {
            v & 16 != 0
        } else {
            self.channels[rx].conf[0] & 16 != 0
        };
        if r == 72 && v == 8 && (i >= 5 || m2m)
            || r == 0 && i < 5 && m2m && self.channels[i].request == 8
        {
            return Err("ADC requires peripheral-to-memory GDMA");
        }
        if r == 72 && v == 7 && i < 5 {
            return Err("SHA has no RX request");
        }
        if m2m
            && (r == 72 && matches!(v, 2..=7)
                || r == 0
                    && i < 5
                    && [rx, rx + 5]
                        .iter()
                        .any(|&j| matches!(self.channels[j].request, 2..=7)))
        {
            return Err("stream request cannot select memory-to-memory GDMA");
        }
        if !m2m && (r == 72 || i < 5 && r == 0) {
            for tx in [false, true] {
                let idx = rx + 5 * usize::from(tx);
                let req = if idx == i && r == 72 {
                    v
                } else {
                    self.channels[idx].request.into()
                };
                if endpoint(req)
                    && (0..5).any(|n| {
                        n != rx
                            && self.channels[n].conf[0] & 16 == 0
                            && self.channels[n + 5 * usize::from(tx)].request == req as u8
                    })
                {
                    return Err("duplicate GDMA request routing");
                }
            }
        }
        let c = &mut self.channels[i];
        let rebind = r == 72
            && (matches!(c.request, 2 | 5..=7) || matches!(v, 2 | 5))
            && v != u32::from(c.request);
        c.write(r, v, i >= 5)?;
        if rebind {
            c.stop();
        }
        if r == 16 {
            self.enabled_channels =
                (self.enabled_channels & !(1 << i)) | (u16::from(c.ena != 0) << i);
        }
        if r == 72 {
            self.lcd_channels = (self.lcd_channels & !(1 << i)) | (u16::from(c.request == 5) << i);
            self.uhci_channels =
                (self.uhci_channels & !(1 << i)) | (u16::from(c.request == 2) << i);
            self.crypto_channels =
                (self.crypto_channels & !(1 << i)) | (u16::from(matches!(c.request, 6 | 7)) << i);
            self.adc_channels = (self.adc_channels & !(1 << i)) | (u16::from(c.request == 8) << i);
            self.audio_channels =
                (self.audio_channels & !(1 << i)) | (u16::from(matches!(c.request, 3 | 4)) << i);
            self.routed_channels =
                (self.routed_channels & !(1 << i)) | (u16::from(endpoint(c.request.into())) << i);
        }
        self.refresh_channel(i);
        Ok(())
    }
    pub(in crate::chip::esp32s3) fn sources(&self) -> u128 {
        let mut sources = u128::from(self.reject.raw && self.reject.ena) << 98;
        let mut pending = self.enabled_channels;
        while pending != 0 {
            let i = pending.trailing_zeros() as usize;
            pending &= pending - 1;
            let c = &self.channels[i];
            let line = if i < 5 {
                interrupt_matrix::GDMA_IN + i
            } else {
                interrupt_matrix::GDMA_OUT + i - 5
            };
            sources |= u128::from(c.ena & c.raw != 0) << line;
        }
        sources
    }
    fn endpoint_channel(&self, port: usize, tx: bool) -> Option<usize> {
        (0..5)
            .filter(|&n| self.channels[n].conf[0] & 16 == 0)
            .map(|n| n + 5 * usize::from(tx))
            .find(|&n| self.channels[n].request == port as u8)
    }
    fn route_legal(&self, i: usize, request: u8) -> bool {
        if request == 8 && i >= 5 || request == 7 && i < 5 {
            return false;
        }
        if self.channels[i % 5].conf[0] & 16 != 0 {
            return !matches!(request, 2..=8);
        }
        request == 63 || self.endpoint_channel(request.into(), i >= 5) == Some(i)
    }
    pub(in crate::chip::esp32s3) fn passive_aes_rx(&self) -> bool {
        self.crypto_channels != 0 && self.channels[..5].iter().any(|c| c.phase == Phase::Armed)
    }
    #[cfg(test)]
    pub(in crate::chip::esp32s3) fn corrupt_crypto_route(&mut self, n: usize) {
        match n {
            0 => self.crypto_channels ^= 1,
            1 => self.scheduled_channels ^= 1,
            2 => self.channels[0].request = 7,
            3 => self.channels[6].request = 6,
            4 => self.channels[0].conf[0] |= 16,
            _ => self.channels[0].phase = Phase::Armed,
        }
    }
    pub(in crate::chip::esp32s3) fn disrupts_crypto(&self, off: u32, v: u32) -> u8 {
        if self.crypto_channels == 0 {
            return 0;
        }
        if off == 0x3c8 && v & 1 != 0 {
            return 3;
        }
        let Some((i, r)) = Self::decode(off) else {
            return 0;
        };
        let c = &self.channels[i];
        if matches!(c.request, 6 | 7)
            && (r == 0 && v & 1 != 0
                || r == 72 && v != u32::from(c.request)
                || r == 32 && ((v >> (20 + u32::from(i < 5))) & 7) == 1)
        {
            1 << (c.request - 6)
        } else {
            0
        }
    }
    pub(in crate::chip::esp32s3) fn arm_aes_rx(&mut self) {
        if let Some(i) = self.endpoint_channel(6, false) {
            let c = &mut self.channels[i];
            if c.phase == Phase::Armed {
                c.phase = Phase::Fetch(0x3fc00000 | (c.link & 0xfffff));
                self.refresh_channel(i);
            }
        }
    }
    pub(in crate::chip::esp32s3) fn pop_tagged(&mut self, port: usize) -> Option<(u8, bool)> {
        let i = self.endpoint_channel(port, true)?;
        let b = self.channels[i].pop()?;
        self.refresh_channel(i);
        Some((b.data, b.eof))
    }
    pub(in crate::chip::esp32s3) fn disrupts_adc(&self, off: u32, v: u32) -> bool {
        if self.adc_channels == 0 {
            return false;
        }
        if off == 0x3c8 {
            return v & 1 != 0;
        }
        Self::decode(off).is_some_and(|(i, r)| {
            self.adc_channels & (1 << i) != 0
                && (r == 0 && v & 1 != 0 || r == 72 && v != 8 || r == 32 && v & (1 << 21) != 0)
        })
    }
    pub(in crate::chip::esp32s3) fn lcd_routed(&self) -> bool {
        self.lcd_channels != 0
    }
    // Drain is the descriptor writeback fence. Only the last byte of a null-linked
    // descriptor is terminal, irrespective of software clearing OUT_EOF.
    pub(in crate::chip::esp32s3) fn pop_lcd(&mut self) -> Option<(u8, bool)> {
        let i = self.endpoint_channel(5, true)?;
        let c = &mut self.channels[i];
        let terminal = c.phase == Phase::Drain && c.next == 0 && c.fifo.len() == 1;
        let byte = c.pop()?;
        self.refresh_channel(i);
        Some((byte.data, terminal))
    }
    pub(in crate::chip::esp32s3) fn lcd_rx_full(&self) -> bool {
        self.endpoint_channel(5, false)
            .is_some_and(|i| self.channels[i].fifo.len() == CAP)
    }
    pub(in crate::chip::esp32s3) fn disrupts_lcd(&self, off: u32, v: u32) -> u8 {
        if self.lcd_channels == 0 {
            return 0;
        }
        if off == 0x3c8 && v & 1 != 0 {
            return 3;
        }
        let Some((i, r)) = Self::decode(off) else {
            return 0;
        };
        if self.lcd_channels & (1 << i) != 0
            && (r == 0 && v & 1 != 0
                || r == 72 && v != 5
                || r == 32 && (v >> (20 + u32::from(i < 5))) & 7 != 0)
        {
            1 << usize::from(i >= 5)
        } else {
            0
        }
    }
    pub(in crate::chip::esp32s3) fn uhci_routed(&self) -> bool {
        self.uhci_channels != 0
    }
    // A replacement link invalidates only this direction's private packet state.
    pub(in crate::chip::esp32s3) fn disrupts_uhci(&self, off: u32, v: u32) -> u8 {
        if self.uhci_channels == 0 {
            return 0;
        }
        if off == 0x3c8 && v & 1 != 0 {
            return 3;
        }
        let Some((i, r)) = Self::decode(off) else {
            return 0;
        };
        if self.channels[i].request == 2
            && (r == 0 && v & 1 != 0
                || r == 72 && v != 2
                || r == 32 && (v >> (20 + u32::from(i < 5))) & 7 != 0)
        {
            1 << usize::from(i >= 5)
        } else {
            0
        }
    }
    pub(in crate::chip::esp32s3) fn adc_routed(&self) -> bool {
        self.adc_channels != 0
    }
    pub(in crate::chip::esp32s3) fn audio_routes(&self) -> bool {
        self.audio_channels != 0
    }
    pub(in crate::chip::esp32s3) fn crypto_routes(&self) -> bool {
        self.crypto_channels != 0
    }
    fn scheduled(&self, i: usize, c: &Channel) -> bool {
        if (self.lcd_channels | self.uhci_channels | self.crypto_channels) & (1 << i) != 0 {
            self.misc & 1 == 0 && c.ready(i >= 5)
        } else {
            !c.parked()
        }
    }
    fn refresh_channel(&mut self, i: usize) {
        let bit = 1 << i;
        self.scheduled_channels = (self.scheduled_channels & !bit)
            | (u16::from(self.scheduled(i, &self.channels[i])) << i);
    }
    pub(in crate::chip::esp32s3) fn has_routes(&self) -> bool {
        let timed = self.lcd_channels
            | self.uhci_channels
            | self.audio_channels
            | self.adc_channels
            | self.crypto_channels;
        self.routed_channels & !timed != 0 || self.scheduled_channels & timed != 0
    }
    pub(in crate::chip::esp32s3) fn active(&self) -> bool {
        self.scheduled_channels != 0
    }
    pub(in crate::chip::esp32s3) fn available(&self, port: usize, tx: bool) -> Availability {
        let Some(n) = self.endpoint_channel(port, tx) else {
            return Availability::Exhausted;
        };
        let c = &self.channels[n];
        let ready = if tx {
            c.can_transmit()
        } else {
            c.can_receive()
        };
        if ready {
            Availability::Ready
        } else if c.parked() {
            Availability::Exhausted
        } else {
            Availability::Waiting
        }
    }
    pub(in crate::chip::esp32s3) fn transmit(&mut self, port: usize) -> u8 {
        let n = self.endpoint_channel(port, true).unwrap();
        let b = self.channels[n].pop().expect("ready TX FIFO").data;
        self.refresh_channel(n);
        b
    }
    pub(in crate::chip::esp32s3) fn receive(&mut self, port: usize, data: u8, eof: bool) {
        let n = self.endpoint_channel(port, false).unwrap();
        self.channels[n].push(Byte { data, eof });
        self.refresh_channel(n);
    }
    pub(in crate::chip::esp32s3) fn missed_rx(&mut self, port: usize) {
        if let Some(n) = self.endpoint_channel(port, false) {
            if self.channels[n].phase == Phase::Tail {
                self.channels[n].raw |= 16;
            }
        }
    }
    pub(in crate::chip::esp32s3) fn reset_spi(&mut self, port: usize) {
        for tx in [false, true] {
            if let Some(n) = self.endpoint_channel(port, tx) {
                self.channels[n].stop();
                self.refresh_channel(n);
            }
        }
    }
    fn m2m(&self, i: usize) -> bool {
        self.channels[i].conf[0] & 16 != 0
            && self.channels[i].request < 2
            && self.channels[i + 5].request < 2
    }
    fn grant_ready(&self, i: usize) -> bool {
        let c = &self.channels[i];
        // M2M RX can have spare descriptors after a packet (IDF's async
        // memcpy reserves three). Do not fetch one after EOF until TX has
        // another packet, or a fresh INLINK_START supplies a new head.
        if i < 5
            && c.conf[0] & 16 != 0
            && c.eof
            && c.current != 0
            && matches!(c.phase, Phase::Fetch(_))
        {
            return self.channels[i + 5].can_transmit() && c.ready(false);
        }
        c.ready(i >= 5)
    }
    fn handshake(&self, i: usize) -> bool {
        self.m2m(i)
            && self.channels[i + 5].can_transmit()
            && (self.channels[i].can_receive()
                || self.channels[i].phase == Phase::Tail && self.channels[i].raw & 16 == 0)
    }
    // No descriptor can be fetched or written back inside this window. The
    // master must already hold its shift byte. Each further FIFO pop takes
    // a byte handoff, even when the DMA arbiter is faster than the shifter.
    pub(in crate::chip::esp32s3) fn private_tx(&self, port: usize) -> Option<TxWindow> {
        let i = self.endpoint_channel(port, true)?;
        if self.misc & 1 != 0 || self.scheduled_channels != 1 << i || self.m2m(i - 5) {
            return None;
        }
        let c = &self.channels[i];
        match c.phase {
            Phase::Drain if !c.fifo.is_empty() => Some(TxWindow {
                desc: c.current,
                start: c.buffer,
                len: 0,
                slots: 0,
                handoffs: c.fifo.len() as u32,
            }),
            Phase::Data => {
                let start = c.buffer + u32::from(c.used);
                // Stay within one SRAM PMS subdivision (also one EDMA page).
                let len = u32::from(c.limit - c.used).min(256 - start % 256);
                Some(TxWindow {
                    desc: c.current,
                    start,
                    len,
                    slots: self.remaining + SLOT * u64::from(len),
                    // Only data beats need FIFO space. Descriptor writeback can
                    // assert RAW on its very next slot, even with a full FIFO.
                    handoffs: len.saturating_sub((CAP - c.fifo.len()) as u32),
                })
            }
            _ => None,
        }
    }

    pub(in crate::chip::esp32s3) fn distance(&self) -> Option<u64> {
        if self.misc & 1 != 0 {
            return None;
        }
        // grant_ready implies a routed endpoint; the memory-to-memory wire
        // requires both halves of a routed pair. Parked channels have no bus
        // work (a drained FIFO can still handshake, so check pairs separately).
        let mut grants = self.routed_channels & self.scheduled_channels;
        while grants != 0 {
            let i = grants.trailing_zeros() as usize;
            if self.grant_ready(i) {
                return Some(self.remaining);
            }
            grants &= grants - 1;
        }
        let mut pairs = self.routed_channels & (self.routed_channels >> 5) & 31;
        while pairs != 0 {
            if self.handshake(pairs.trailing_zeros() as usize) {
                return Some(self.remaining);
            }
            pairs &= pairs - 1;
        }
        None
    }
    pub(in crate::chip::esp32s3) fn defer_beat(&mut self) {
        self.remaining = SLOT
    }
    pub(in crate::chip::esp32s3) fn elapse(&mut self, q: u64, mut memory: Memory<'_>) {
        self.remaining -= q;
        if self.remaining != 0 {
            return;
        }
        self.remaining = SLOT;
        let selected = (0..10)
            .map(|k| (self.cursor + k) % 10)
            .filter(|&i| self.grant_ready(i))
            .max_by_key(|&i| {
                (
                    if self.misc & 4 == 0 {
                        self.channels[i].pri
                    } else {
                        0
                    },
                    9 - (i + 10 - self.cursor) % 10,
                )
            });
        if let Some(i) = selected {
            self.cursor = (i + 1) % 10;
            let c = &mut self.channels[i];
            let mut bus = Bus {
                memory: &mut memory,
                reject: &mut self.reject,
                channel: (i % 5) as u8,
                request: c.request,
            };
            if let Err(fault) = c.beat(&mut bus, i >= 5) {
                c.phase = Phase::Fault;
                match fault {
                    Fault::Descriptor => c.raw |= if i >= 5 { 4 } else { 8 },
                    Fault::Transport(d) => self.diagnostic = Some(d),
                    Fault::Translation => (),
                }
                c.stage.clear();
                c.fifo.clear();
            }
            self.refresh_channel(i);
        }
        for i in 0..5 {
            if self.handshake(i) {
                if self.channels[i].phase == Phase::Tail {
                    self.channels[i].raw |= 16;
                } else if let Some(byte) = self.channels[i + 5].pop() {
                    self.channels[i].push(byte);
                    self.refresh_channel(i);
                    self.refresh_channel(i + 5);
                }
            }
        }
    }
}
