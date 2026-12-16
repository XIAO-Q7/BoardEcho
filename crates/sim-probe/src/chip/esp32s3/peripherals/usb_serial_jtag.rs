//! ESP32-S3 serial endpoints. SOF and bulk IN completion are independent.
//! No USB bitstream, OTG, or JTAG TAP is modeled.
use std::collections::VecDeque;

pub(crate) const BASE: u64 = 0x6003_8000;
pub(crate) const INTERVAL: u64 = 480_000;
// Full speed: 480 MHz timebase / 12 Mbit/s. Token, data framing, ACK and
// turnaround, rounded to 96 bits. Ignore stuffing and host jitter.
const BIT: u64 = 40;
const OVERHEAD: u64 = 96 * BIT;
// A short packet completes a host read. The reference host needs about
// 24 us before polling again; a full packet continues the same transfer.
const REARM: u64 = 24 * 480;
fn transaction(len: u8) -> u64 {
    OVERHEAD + u64::from(len) * 8 * BIT
}
pub(crate) const SAFE: u64 = (1 << 53) - 1;
const EMPTY: u32 = 8;
const MASK: u32 = 0xfff;

/// The staging RAM is part of the controller, independent of host queue storage.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Fifo {
    bytes: [u8; 64],
    used: u8,
}

impl Default for Fifo {
    fn default() -> Self {
        Self {
            bytes: [0; 64],
            used: 0,
        }
    }
}
impl Fifo {
    fn push(&mut self, byte: u8) {
        self.bytes[usize::from(self.used)] = byte;
        self.used += 1;
    }
    fn data(&self) -> &[u8] {
        &self.bytes[..usize::from(self.used)]
    }
    fn valid(&self) -> bool {
        self.bytes
            .get(usize::from(self.used)..)
            .is_some_and(|tail| tail.iter().all(|&b| b == 0))
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Endpoints {
    tx: Fifo,
    sealed: bool,
    ack: u8,
    rx: Option<Fifo>,
    pos: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Registers {
    ep: Endpoints,
    raw: u32,
    ena: u32,
    conf: u32,
    test: u32,
    jfifo: u32,
    misc: u32,
    mem: u32,
    date: u32,
    frame: u16,
}
impl Default for Registers {
    fn default() -> Self {
        Self {
            ep: Endpoints::default(),
            raw: EMPTY,
            ena: 0,
            conf: 0x4200,
            test: 0,
            jfifo: 0,
            misc: 0,
            mem: 2,
            date: 0x02101200,
            frame: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsbPacket {
    pub index: u64,
    pub quanta: u64,
    pub frame: u16,
    pub bytes: Vec<u8>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsbPage {
    pub first: u64,
    pub next: u64,
    pub end: u64,
    pub packets: Vec<UsbPacket>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsbState {
    pub attached: bool,
    pub apb_link_gaps: u32,
    pub tx_pending: bool,
    pub open: bool,
    pub effective_link: bool,
    pub frame: u16,
    pub rts: bool,
    pub dtr: bool,
    pub download: bool,
    pub pending_packets: usize,
    pub first: u64,
    pub end: u64,
}
pub enum UsbControl {
    BusReset,
    Lines {
        rts: bool,
        dtr: bool,
    },
    SetLineCoding {
        baud: u32,
        stop: u8,
        parity: u8,
        data_bits: u8,
    },
    SendBreak {
        duration_ms: u16,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct UsbSerialJtag {
    regs: Registers,
    bulk_in: bool,
    ack_due: Option<u64>,
    poll_after: u64,
    apb_link_gaps: u32,
    pub(crate) due: Option<u64>,
    restart: bool,
    pub(crate) attached: bool,
    open: bool,
    rts: bool,
    dtr: bool,
    download: bool,
    pending: VecDeque<Vec<u8>>,
    capture: VecDeque<UsbPacket>,
    first: u64,
}
impl UsbSerialJtag {
    pub(crate) fn use_bulk_host(&mut self) {
        self.bulk_in = true;
    }
    pub(crate) fn clock_gap(&mut self) {
        if self.due.is_some() {
            self.apb_link_gaps = self.apb_link_gaps.saturating_add(1);
        }
    }
    pub(crate) fn next_edge(&self) -> Option<u64> {
        self.due
            .map(|sof| self.ack_due.map_or(sof, |ack| ack.min(sof)))
    }
    pub(crate) fn irq(&self) -> bool {
        self.regs.raw & self.regs.ena != 0
    }
    pub(crate) fn phy_ready(&self) -> bool {
        let c = self.regs.conf;
        c & 0x4001 == 0x4000
            && c & 6 != 6
            && c & 0x300 != 0x100
            && self.regs.test & 1 == 0
            && self.regs.mem & 1 == 0
    }
    pub(crate) fn reset(&mut self) {
        self.regs = Default::default();
        self.ack_due = None;
        self.poll_after = 0;
        self.due = None;
        self.restart = true;
        // These are host-driven line levels: resetting the digital domain
        // does not generate another RTS edge on a connected cable.
        self.pending.clear();
    }
    fn clear_host(&mut self) {
        self.ack_due = None;
        self.poll_after = 0;
        self.rts = false;
        self.dtr = false;
        self.download = false;
        self.pending.clear();
    }
    pub(crate) fn attach(&mut self, attached: bool, open: bool) -> Result<(), String> {
        if open && !attached {
            return Err("detached USB port cannot be open".into());
        }
        if attached != self.attached {
            self.restart = true;
            if !attached {
                self.clear_host();
            }
        }
        self.attached = attached;
        self.open = open;
        Ok(())
    }
    pub(crate) fn enqueue(&mut self, bytes: &[u8]) -> Result<(), String> {
        if !self.open {
            return Err("USB serial port is closed".into());
        }
        if bytes.len() > 4096 {
            return Err("USB write exceeds 4096 bytes".into());
        }
        // Every packet is <=64 bytes, so the slot cap also bounds total payload.
        if self.pending.len() + bytes.len().div_ceil(64).max(1) > 256 {
            return Err("USB host OUT queue is full".into());
        }
        if bytes.is_empty() {
            self.pending.push_back(Vec::new());
        } else {
            self.pending.extend(bytes.chunks(64).map(<[u8]>::to_vec));
        }
        Ok(())
    }
    /// Returns true only for the edge requesting a digital-core reboot.
    pub(crate) fn control(&mut self, control: UsbControl, flash: bool) -> Result<bool, String> {
        if self.due.is_none() {
            return Err("USB control requires an effective link".into());
        }
        match control {
            UsbControl::BusReset => {
                self.clear_host();
                self.regs.ep = Default::default();
                self.regs.frame = 0;
                self.regs.raw = EMPTY | 0x200;
                self.due = None;
                self.restart = true;
            }
            UsbControl::Lines { rts, dtr } => {
                let reboot = rts && !dtr && (!self.rts || self.dtr);
                if reboot && self.download {
                    return Err("USB ROM download mode unsupported".into());
                }
                if reboot && !flash {
                    return Err("USB digital reset requires flash boot".into());
                }
                (self.rts, self.dtr) = (rts, dtr);
                if !rts {
                    self.download = dtr;
                }
                return Ok(reboot);
            }
            UsbControl::SetLineCoding {
                stop,
                parity,
                data_bits,
                ..
            } if stop > 2 || parity > 4 || !matches!(data_bits, 5..=8 | 16) => {
                return Err("invalid USB line coding".into())
            }
            UsbControl::SetLineCoding { .. } | UsbControl::SendBreak { .. } => (),
        }
        Ok(false)
    }
    pub(crate) fn peek(&self, off: u64) -> Option<u32> {
        let r = &self.regs;
        let e = &r.ep;
        let rx = e.rx.as_ref().map(Fifo::data).unwrap_or_default();
        Some(match off {
            0 => u32::from(rx.get(e.pos).copied().unwrap_or(0)),
            4 => (u32::from(!e.sealed) << 1) | (u32::from(e.pos < rx.len()) << 2),
            8 => r.raw,
            12 => r.raw & r.ena,
            16 => r.ena,
            20 => 0,
            24 => r.conf,
            28 => r.test,
            32 => 0x44 | r.jfifo,
            36 => r.frame.into(),
            0x28 | 0x30 | 0x34 => 1,
            0x2c if self.bulk_in && e.tx.used == 64 => 2,
            0x2c => 1 | (u32::from(e.tx.used.max(e.ack))) << 2 | u32::from(e.ack) << 9,
            0x38 | 0x40 => 0,
            0x3c => {
                if e.rx.is_some() {
                    ((rx.len() + 2) as u32) << 2 | (e.pos as u32) << 9 | (rx.len() as u32) << 16
                } else {
                    0
                }
            }
            0x44 => r.misc,
            0x48 => r.mem,
            0x80 => r.date,
            _ => return None,
        })
    }
    pub(crate) fn pop(&mut self) -> u32 {
        let e = &mut self.regs.ep;
        if let Some(b) = e.rx.as_ref().and_then(|b| b.data().get(e.pos)) {
            e.pos += 1;
            (*b).into()
        } else {
            0
        }
    }
    pub(crate) fn write(&mut self, off: u64, v: u32) -> bool {
        let r = &mut self.regs;
        let e = &mut r.ep;
        match off {
            0 if !e.sealed => {
                e.ack = 0;
                e.tx.push(v as u8);
                e.sealed = e.tx.used == 64;
            }
            4 => {
                if v & 1 != 0 {
                    e.sealed = true;
                    e.ack = 0;
                }
            }
            16 => r.ena = v & MASK,
            20 => r.raw &= !(v & MASK),
            24 if v <= 0x1ffff => r.conf = v,
            28 if v <= 0x7f => r.test = v & 15,
            32 if v <= 0x3ff => r.jfifo = v & 0x300,
            0x44 if v <= 1 => r.misc = v,
            0x48 if v <= 3 => r.mem = v,
            0x80 => r.date = v,
            _ => return false,
        }
        true
    }
    pub(crate) fn arm(&mut self, now: u64, eligible: bool) {
        if !eligible {
            self.due = None
        } else if self.due.is_none() {
            self.due = Some(now.saturating_add(INTERVAL));
        }
        if !eligible || !self.open || !self.regs.ep.sealed {
            self.ack_due = None;
        } else if self.bulk_in && self.ack_due.is_none() {
            let ready = now.max(self.poll_after);
            let duration = transaction(self.regs.ep.tx.used);
            let sof = self.due.unwrap();
            // Do not put a transaction across the SOF reservation.
            let start = if ready < sof && ready.saturating_add(duration) >= sof {
                sof
            } else {
                ready
            };
            self.ack_due = Some(start.saturating_add(duration));
        }
    }
    pub(crate) fn edge(&mut self, now: u64) {
        debug_assert_eq!(self.next_edge(), Some(now));
        let sof = self.due == Some(now);
        let ack = !self.bulk_in || self.ack_due == Some(now);
        let r = &mut self.regs;
        if sof {
            r.frame = if self.restart {
                1
            } else {
                (r.frame + 1) & 2047
            };
            self.restart = false;
            self.due = Some(now.saturating_add(INTERVAL));
            r.raw |= 2;
        }
        if !self.open {
            return;
        }
        r.raw |= 0x100;
        let e = &mut r.ep;
        if ack && e.sealed {
            self.ack_due = None;
            if self.bulk_in {
                self.poll_after = if e.tx.used < 64 {
                    now.saturating_add(REARM)
                } else {
                    now
                };
            }
            let index = self.first + self.capture.len() as u64;
            // Each ACK consumes at least one transaction, even across sessions.
            debug_assert!(index < SAFE);
            if self.capture.len() == 1024 {
                self.capture.pop_front();
                self.first += 1;
            }
            e.ack = e.tx.used;
            self.capture.push_back(UsbPacket {
                index,
                quanta: now,
                frame: r.frame,
                bytes: std::mem::take(&mut e.tx).data().to_vec(),
            });
            e.sealed = false;
            r.raw |= EMPTY;
        }
        if sof && e.rx.as_ref().is_none_or(|b| usize::from(b.used) == e.pos) {
            if let Some(bytes) = self.pending.pop_front() {
                r.raw |= if bytes.is_empty() { 0x400 } else { 4 };
                let mut rx = Fifo::default();
                for b in bytes {
                    rx.push(b);
                }
                e.rx = Some(rx);
                e.pos = 0;
            }
        }
    }
    pub(crate) fn state(&self) -> UsbState {
        UsbState {
            attached: self.attached,
            apb_link_gaps: self.apb_link_gaps,
            tx_pending: self.regs.ep.sealed,
            open: self.open,
            effective_link: self.due.is_some(),
            frame: self.regs.frame,
            rts: self.rts,
            dtr: self.dtr,
            download: self.download,
            pending_packets: self.pending.len(),
            first: self.first,
            end: self.first + self.capture.len() as u64,
        }
    }
    pub(crate) fn page(&self, from: u64, limit: usize) -> Result<UsbPage, String> {
        let end = self.first + self.capture.len() as u64;
        if !(self.first..=end).contains(&from) || from > SAFE || !(1..=256).contains(&limit) {
            return Err("invalid USB capture cursor or limit".into());
        }
        let packets: Vec<_> = self
            .capture
            .iter()
            .skip((from - self.first) as usize)
            .take(limit)
            .cloned()
            .collect();
        Ok(UsbPage {
            first: self.first,
            next: from + packets.len() as u64,
            end,
            packets,
        })
    }
    #[cfg(test)]
    pub(crate) fn seed_all_interrupts(&mut self) {
        self.regs.raw = MASK;
    }
    #[cfg(test)]
    pub(crate) fn corrupt(&mut self, n: usize, now: u64) {
        match n {
            0 => self.regs.raw |= 0x1000,
            1 => self.regs.ep.tx.used = 64,
            2 => self.regs.ep.pos = 65,
            3 => self.due = Some(now),
            4 => self.due = Some(now + INTERVAL + 1),
            5 => self.due = Some(now + 1),
            6 => self.regs.frame = 2048,
            7 => self.regs.ep.ack = 65,
            8 => self.open = true,
            9 => {
                self.attached = true;
                self.pending.resize(257, Vec::new());
            }
            10 => {
                self.attached = true;
                self.pending.push_back(vec![0; 65]);
            }
            11 => self.first = u64::MAX,
            12 => self.capture.push_back(UsbPacket {
                index: 1,
                quanta: now,
                frame: 0,
                bytes: vec![],
            }),
            13 => self.capture.push_back(UsbPacket {
                index: 0,
                quanta: now + 1,
                frame: 0,
                bytes: vec![],
            }),
            14 => {
                self.regs.ep.rx = Some(Fifo {
                    used: 65,
                    ..Default::default()
                })
            }
            15 => self.regs.ena = 0x1000,
            16 => self.download = true,
            17 => self.regs.conf = 1 << 20,
            21 => self.regs.ep.tx.bytes[63] = 1,
            _ => unreachable!(),
        }
    }
    pub(crate) fn valid(&self, now: u64, reset: bool) -> bool {
        let r = &self.regs;
        let e = &r.ep;
        let mut last = None;
        let interval = if self.bulk_in { OVERHEAD } else { INTERVAL };
        r.raw & !MASK == 0
            && (self.poll_after == 0
                || self.bulk_in && self.attached && self.poll_after <= now.saturating_add(REARM))
            && self.ack_due.is_some()
                == (self.bulk_in && self.due.is_some() && self.open && e.sealed)
            && self
                .ack_due
                .is_none_or(|q| q > now && q - now <= REARM + 2 * transaction(e.tx.used))
            && r.ena & !MASK == 0
            && r.conf <= 0x1ffff
            && r.test <= 15
            && r.jfifo & !0x300 == 0
            && r.misc <= 1
            && r.mem <= 3
            && r.frame < 2048
            && e.tx.valid()
            && (e.tx.used < 64 || e.sealed && e.tx.used == 64)
            && e.ack <= 64
            && (e.ack == 0 || e.tx.used == 0 && !e.sealed)
            && e.rx.as_ref().is_none_or(Fifo::valid)
            && e.pos <= e.rx.as_ref().map_or(0, |f| usize::from(f.used))
            && self.due.is_none_or(|q| {
                q.checked_sub(now)
                    .is_some_and(|d| (1..=INTERVAL).contains(&d))
            })
            && (self.attached
                || !self.open
                    && self.pending.is_empty()
                    && !self.dtr
                    && !self.rts
                    && !self.download)
            && (self.rts || self.download == self.dtr)
            && (!self.rts || self.dtr || !self.download)
            && (!reset
                || *r == Registers::default() && self.due.is_none() && self.pending.is_empty())
            && self.pending.len() <= 256
            && self.pending.iter().all(|b| b.len() <= 64)
            && self.capture.len() <= 1024
            && (self.first == 0 || self.capture.len() == 1024)
            && self
                .first
                .checked_add(self.capture.len() as u64)
                .is_some_and(|end| end <= now / interval && end <= SAFE)
            && self.capture.iter().enumerate().all(|(i, p)| {
                let ok = p.index == self.first + i as u64
                    && p.bytes.len() <= 64
                    && p.frame < 2048
                    && p.quanta <= SAFE
                    && p.quanta <= now
                    && p.quanta >= (p.index + 1) * interval
                    && last.is_none_or(|q| p.quanta.checked_sub(q).is_some_and(|d| d >= interval));
                last = Some(p.quanta);
                ok
            })
    }
}
