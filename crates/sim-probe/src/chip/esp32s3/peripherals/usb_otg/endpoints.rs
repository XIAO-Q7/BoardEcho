//! Guest endpoints and a separate, one-token-at-a-time full-speed test host.
use super::{
    dma::{span, Bus},
    UsbOtg, ENABLE,
};
#[derive(Clone, PartialEq, Default)]
pub(super) struct Endpoint {
    pub ctl: u32,
    pub int: u32,
    pub size: u32,
    pub dma: u32,
}
impl Endpoint {
    pub fn valid(&self) -> bool {
        self.int & !0xf77f == 0 && self.ctl & !0x83ef87ff == 0
    }
}
#[derive(Clone, PartialEq, Debug)]
pub enum HostToken {
    Attach,
    Detach,
    Reset,
    Sof(u16),
    Suspend,
    Resume,
    Setup {
        address: u8,
        bytes: [u8; 8],
    },
    Out {
        address: u8,
        ep: u8,
        pid: u8,
        bytes: Vec<u8>,
    },
    In {
        address: u8,
        ep: u8,
        capacity: u8,
    },
}
#[derive(Clone, PartialEq, Debug)]
pub enum Handshake {
    Ack(Vec<u8>),
    Nak,
    Stall,
    Fault,
}
#[derive(Clone, PartialEq, Default)]
pub(super) struct DeviceBus {
    present: bool,
    token: Option<HostToken>,
    pub result: Option<Handshake>,
    pub due: Option<u64>,
    beat: bool,
    offset: usize,
    data: Vec<u8>,
    address: u8,
    pending: Option<u8>,
    control: bool,
}
impl DeviceBus {
    pub fn valid(&self) -> bool {
        self.address < 128
            && self.pending.is_none_or(|a| a < 128)
            && self.token.as_ref().is_none_or(|t| match t {
                HostToken::Setup { address, .. } => *address < 128,
                HostToken::In {
                    address,
                    ep,
                    capacity,
                } => *address < 128 && *ep <= 6 && *capacity <= 64,
                HostToken::Out {
                    address,
                    ep,
                    pid,
                    bytes,
                } => *address < 128 && *ep <= 6 && matches!(pid, 0 | 2) && bytes.len() <= 64,
                HostToken::Sof(f) => *f < 2048,
                _ => true,
            })
            && (!self.beat || self.token.is_some() && self.offset < self.data.len())
            && self
                .result
                .as_ref()
                .is_none_or(|h| !matches!(h,Handshake::Ack(b) if b.len()>64))
            && self.token.is_some() == self.due.is_some()
            && self.due.is_none_or(|d| d > 0 && d <= 4800010)
            && self.data.len() <= 64
            && self.offset <= 64
    }
    pub fn grant_due(&self) -> bool {
        self.beat
    }
    pub fn contact_token(&self) -> bool {
        matches!(self.token, Some(HostToken::Attach | HostToken::Detach))
    }
    pub fn busy(&self) -> bool {
        self.token.is_some()
    }
    pub fn cancel(&mut self) {
        self.due = None;
        self.token = None;
        self.beat = false;
        self.data.clear();
        self.control = false;
        self.pending = None
    }
}
impl UsbOtg {
    pub fn host_token(&mut self, t: HostToken) -> Result<(), String> {
        use HostToken::*;
        if self.host || self.dev.busy() {
            return Err("USB OTG device bus unavailable".into());
        }
        let n = match &t {
            Attach if !self.dev.present => 0,
            Detach if self.dev.present => 0,
            Reset | Suspend | Resume if self.device_link() => 0,
            Sof(f) if self.device_link() && *f < 2048 => 0,
            Setup { address, .. } if self.device_link() && *address < 128 => 8,
            Out {
                address,
                ep,
                pid,
                bytes,
            } if self.device_link()
                && *address < 128
                && *ep <= 6
                && matches!(pid, 0 | 2)
                && bytes.len() <= 64 =>
            {
                bytes.len()
            }
            In {
                address,
                ep,
                capacity,
            } if self.device_link() && *address < 128 && *ep <= 6 && *capacity <= 64 => {
                *capacity as usize
            }
            _ => return Err("invalid USB OTG test-host token".into()),
        };
        self.dev.result = None;
        self.dev.token = Some(t);
        self.dev.due = Some((93 + 8 * n as u64) * 40);
        self.dev.beat = false;
        self.dev.offset = 0;
        self.dev.data.clear();
        Ok(())
    }
    pub fn host_result(&self) -> Option<Handshake> {
        self.dev.result.clone()
    }
    pub(super) fn device_link(&self) -> bool {
        !self.host && self.dev.present && self.phy() && self.session(false) && self.dctl & 2 == 0
    }
    pub(super) fn write_ep(&mut self, dir: usize, n: usize, off: u32, v: u32) -> bool {
        let e = &mut self.ep[dir][n];
        match off {
            0 => {
                let mut ctl =
                    (v & if n == 0 { 3 } else { 2047 }) | v & 0x03ec8000 | e.ctl & 0x80030000;
                if n == 0 {
                    ctl |= 1 << 15
                }
                if v & (1 << 27) != 0 {
                    ctl |= 1 << 17
                }
                if v & (1 << 26) != 0 {
                    ctl &= !(1 << 17)
                }
                if n != 0 && v & (1 << 28) != 0 {
                    ctl &= !(1 << 16)
                }
                if n != 0 && v & (1 << 29) != 0 {
                    ctl |= 1 << 16
                }
                if v & (1 << 30) != 0 && e.ctl & ENABLE != 0 {
                    ctl &= !ENABLE;
                    e.int |= 2
                } else if v & ENABLE != 0 {
                    ctl |= ENABLE
                }
                e.ctl = ctl
            }
            8 => e.int &= !(v & 0xf77f),
            16 => {
                e.size = v & if n != 0 {
                    0x63f8ffff
                } else if dir == 0 {
                    0x18007f
                } else {
                    0x6008007f
                }
            }
            20 => e.dma = v,
            24 | 28 => {}
            _ => return false,
        }
        true
    }
    pub(super) fn device_edge(&mut self, bus: &mut Bus<'_>, apb: u64) {
        use HostToken::*;
        let Some(t) = self.dev.token.clone() else {
            return;
        };
        let mut reply = Handshake::Ack(vec![]);
        match t {
            Attach => self.dev.present = true,
            Detach => {
                self.dev.present = false;
                self.raw |= 1 << 29;
                self.dev.address = 0;
                self.dev.control = false
            }
            Reset => {
                if !self.dev.beat && self.dev.offset == 0 {
                    self.raw |= 1 << 12;
                    self.dev.address = 0;
                    self.dev.pending = None;
                    self.dev.control = false;
                    self.dcfg &= !(127 << 4);
                    self.ep = Default::default();
                    self.rx.clear();
                    self.status.clear();
                    self.tx.iter_mut().for_each(|q| q.clear());
                    self.dev.offset = 1;
                    self.dev.due = Some(4800010);
                    return;
                }
                self.raw |= 1 << 13;
                self.dsts = 6
            }
            Sof(f) => {
                self.dsts = self.dsts & !(0x3fff << 8) | u32::from(f) << 8;
                self.raw |= 8
            }
            Suspend => {
                self.dsts |= 1;
                self.raw |= 1 << 11
            }
            Resume => {
                self.dsts &= !1;
                self.raw |= 1 << 31
            }
            _ => {
                let setup = matches!(t, Setup { .. });
                let (address, n, dir, pid, mut data, cap) = match t {
                    Setup { address, bytes } => (address, 0, 1, 0, bytes.to_vec(), 8),
                    Out {
                        address,
                        ep,
                        pid,
                        bytes,
                    } => {
                        let n = bytes.len();
                        (address, ep as usize, 1, pid, bytes, n)
                    }
                    In {
                        address,
                        ep,
                        capacity,
                    } => (address, ep as usize, 0, 0, vec![], capacity as usize),
                    _ => unreachable!(),
                };
                let layout = self.layout(false);
                let e = &mut self.ep[dir][n];
                let mps = if n == 0 {
                    64 >> (e.ctl & 3)
                } else {
                    (e.ctl & 2047) as usize
                };
                let fifo = if dir == 0 {
                    ((e.ctl >> 22) & 15) as usize
                } else {
                    0
                };
                let size = (e.size & if n == 0 { 127 } else { 65535 }) as usize;
                let dma = self.ahb & 32 != 0;
                let len = if dir == 0 {
                    size.min(mps).min(cap)
                } else {
                    cap
                };
                if address != self.dev.address || self.dsts & 1 != 0 {
                    reply = Handshake::Nak
                } else if !setup && e.ctl & (1 << 21) != 0 {
                    reply = Handshake::Stall
                } else if e.ctl & ENABLE == 0 && !setup
                    || setup && (e.size >> 29 & 3) == 0
                    || !setup && (e.ctl & (1 << 17) != 0 || self.dctl & (4 << dir) != 0)
                {
                    reply = Handshake::Nak
                } else if !layout
                    || fifo > 4
                    || mps == 0
                    || mps > 64
                    || n != 0 && (e.ctl & 0x8000 == 0 || !matches!(e.ctl >> 18 & 3, 2 | 3))
                    || len > mps
                    || len > size && !setup
                    || self.dcfg & (1 << 23) != 0
                {
                    reply = Handshake::Fault
                } else if !setup && dir == 1 && pid != ((e.ctl >> 16 & 1) * 2) as u8 { /* duplicate OUT */
                } else {
                    if dma && len != 0 {
                        if !self.dev.beat {
                            if e.dma & 3 != 0 || !span(e.dma, len as u32) {
                                reply = Handshake::Fault
                            } else {
                                self.dev.data = if dir == 1 { data.clone() } else { vec![0; len] };
                                self.dev.beat = true;
                                self.dev.due = Some(apb);
                                return;
                            }
                        } else {
                            let pos = self.dev.offset;
                            let end = (pos + 4).min(len);
                            if end > self.dev.data.len()
                                || pos >= end
                                || e.dma.checked_add(len as u32).is_none()
                                || bus
                                    .beat(
                                        e.dma + pos as u32,
                                        &mut self.dev.data[pos..end],
                                        dir == 1,
                                    )
                                    .is_err()
                            {
                                reply = Handshake::Fault
                            } else {
                                self.dev.offset = end;
                                if end < len {
                                    self.dev.due = Some(apb);
                                    return;
                                }
                                e.dma += len as u32;
                                if dir == 0 {
                                    data = self.dev.data.clone()
                                }
                            }
                        }
                    } else if !dma && dir == 0 {
                        if self.tx[fifo].len() < len.div_ceil(4) {
                            reply = Handshake::Nak
                        } else {
                            for w in self.tx[fifo].drain(..len.div_ceil(4)) {
                                data.extend(w.to_le_bytes())
                            }
                            data.truncate(len)
                        }
                    } else if !dma {
                        if self.rx.len() + len.div_ceil(4) > self.rx_size as usize
                            || self.status.len() > 254
                        {
                            reply = Handshake::Nak
                        } else {
                            self.status.push_back(
                                n as u32
                                    | (len as u32) << 4
                                    | u32::from(pid) << 15
                                    | (if setup { 6 } else { 2 }) << 17,
                            );
                            for bytes in data.chunks(4) {
                                let mut w = [0; 4];
                                w[..bytes.len()].copy_from_slice(bytes);
                                self.rx.push_back(u32::from_le_bytes(w))
                            }
                        }
                    }
                    if matches!(reply, Handshake::Ack(_)) {
                        let pkts = (e.size >> 19 & 127).saturating_sub(1);
                        e.size =
                            (e.size & !0x03f8ffff) | pkts << 19 | size.saturating_sub(len) as u32;
                        if setup {
                            e.size -= 1 << 29;
                            e.int |= 1 << 15 | 8;
                            if self.dev.control {
                                e.int |= 1 << 6
                            }
                            self.dev.control = true;
                            self.dev.pending = None;
                            e.ctl = (e.ctl & !(ENABLE | 1 << 21)) | 1 << 16;
                            self.ep[0][0].ctl = (self.ep[0][0].ctl & !(ENABLE | 1 << 21)) | 1 << 16;
                            if !dma {
                                self.status.push_back(4 << 17)
                            }
                        } else {
                            e.ctl ^= 1 << 16;
                            if pkts == 0 || len < mps || size == len {
                                e.int |= 1;
                                e.ctl &= !ENABLE;
                                if !dma && dir == 1 {
                                    self.status.push_back(n as u32 | 3 << 17)
                                }
                            }
                            if n == 0 && len == 0 {
                                if let Some(a) = self.dev.pending.take() {
                                    self.dev.address = a
                                }
                                self.dev.control = false
                            }
                            if dir == 0 {
                                reply = Handshake::Ack(data)
                            }
                        }
                    }
                }
                if reply == Handshake::Fault {
                    self.ep[dir][n].int |= 6;
                    self.ep[dir][n].ctl &= !ENABLE
                }
            }
        }
        self.dev.result = Some(reply);
        self.dev.token = None;
        self.dev.due = None;
        self.dev.beat = false;
        self.dev.offset = 0
    }
    pub(super) fn set_dcfg(&mut self, v: u32) {
        self.dcfg = v & 0x01801ff7;
        let a = (v >> 4 & 127) as u8;
        if self.dev.control {
            self.dev.pending = Some(a)
        } else {
            self.dev.address = a
        }
    }
}
