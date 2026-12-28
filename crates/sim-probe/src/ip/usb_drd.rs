//! STM32 32-bit PMA peripheral, device mode. The host supplies tokens, never class data.
use super::access;
use crate::{
    component::*,
    fabric::frame::{UsbHostEvent as Token, UsbPacket},
};
const RX: u32 = 0x8000;
const TX: u32 = 0x80;
const SETUP: u32 = 0x800;
const RESET: u32 = 0x400;
const PMAOVR: u32 = 0x4000;
#[derive(Clone, Debug)]
struct Transfer {
    due: u64,
    slot: usize,
    descriptor: u32,
    token: Token,
    payload: Vec<u8>,
}
#[derive(Clone, Debug)]
pub struct UsbDrd {
    ep: [u32; 8],
    cntr: u32,
    flags: u32,
    frame_number: u16,
    daddr: u32,
    bcdr: u32,
    pma: [u8; 2048],
    apb: bool,
    kernel: bool,
    supply: bool,
    hz: u64,
    pending: Option<Transfer>,
    packets: Vec<UsbPacket>,
}
impl Default for UsbDrd {
    fn default() -> Self {
        Self {
            ep: [0; 8],
            cntr: 3,
            flags: 0,
            frame_number: 0,
            daddr: 0,
            bcdr: 0,
            pma: [0; 2048],
            apb: false,
            kernel: false,
            supply: false,
            hz: 1,
            pending: None,
            packets: vec![],
        }
    }
}
impl UsbDrd {
    pub fn clock(&mut self, on: bool, kernel: Option<f64>, hz: u64, supply: bool) {
        self.apb = on;
        // ClockBinding supplies HCLK / peripheral frequency, not Hz.
        self.kernel = kernel == Some(hz as f64 / 48_000_000.);
        self.hz = hz;
        self.supply = supply;
        if !self.connected() {
            self.pending = None;
        }
    }
    fn connected(&self) -> bool {
        self.apb
            && self.kernel
            && self.supply
            && self.cntr & 0x80000003 == 0
            && self.bcdr & 0x8000 != 0
    }
    pub fn packets(&mut self) -> Vec<UsbPacket> {
        std::mem::take(&mut self.packets)
    }
    pub fn validate(t: &Token) -> Result<(), &'static str> {
        t.validate()?;
        if t.endpoint() >= 16 || matches!(t,Token::Out{data,..} if data.len()>1023) {
            return Err("invalid FS transaction");
        }
        Ok(())
    }
    fn slot(&self, ep: u8, input: bool) -> Option<usize> {
        self.ep
            .iter()
            .position(|v| v & 15 == u32::from(ep) && v & (if input { 0x30 } else { 0x3000 }) != 0)
    }
    fn desc(&self, i: usize, rx: bool) -> u32 {
        let n = i * 8 + usize::from(rx) * 4;
        u32::from_le_bytes(self.pma[n..n + 4].try_into().unwrap())
    }
    pub(crate) fn receive_sof(&mut self, number: u16) -> bool {
        if !self.connected() {
            return false;
        }
        self.frame_number = number;
        self.flags |= 1 << 9;
        true
    }
    pub fn token(&mut self, now: u64, t: Token) {
        if !self.connected() {
            return;
        }
        if t == Token::Reset {
            self.pending = None;
            self.ep.fill(0);
            self.daddr = 0;
            self.flags = RESET;
            self.frame_number = 0;
            return;
        }
        if self.pending.is_some() {
            self.flags |= 1 << 13;
            return;
        }
        if self.daddr & 128 == 0 {
            return;
        }
        let input = matches!(t, Token::In { .. });
        let Some(i) = self.slot(t.endpoint(), input) else {
            return;
        };
        // Sample endpoint ownership and the active descriptor at token time.
        // There is at most one transaction on this physical bus. NAK/STALL
        // must not turn into a successful transfer if firmware re-arms later.
        let ep = self.ep[i];
        if matches!(t, Token::Setup { .. }) {
            if ep & 0x600 != 0x200 {
                return;
            }
        } else if (ep >> if input { 4 } else { 12 }) & 3 != 3 {
            return;
        }
        let descriptor = self.desc(i, !input);
        let n = match &t {
            Token::Setup { .. } => 8,
            Token::Out { data, .. } => data.len(),
            Token::In { .. } => ((descriptor >> 16) & 1023) as usize,
            _ => return,
        };
        let addr = (descriptor & 65535) as usize;
        let payload = if input {
            self.pma.get(addr..addr + n).unwrap_or_default().to_vec()
        } else {
            vec![]
        };
        let positions = ((89 + 8 * n as u64) * self.hz).div_ceil(12_000_000);
        self.pending = now.checked_add(positions.max(1)).map(|due| Transfer {
            due,
            slot: i,
            descriptor,
            token: t,
            payload,
        });
    }
    fn complete(&mut self, transfer: Transfer) {
        let Transfer {
            due: now,
            slot: i,
            descriptor: desc,
            token: t,
            payload,
        } = transfer;
        let input = matches!(t, Token::In { .. });
        let setup = matches!(t, Token::Setup { .. });
        let endpoint = t.endpoint();
        let e = self.ep[i];
        if e & 15 != u32::from(endpoint) {
            return;
        }
        let addr = (desc & 65535) as usize;
        if input {
            if payload.len() != ((desc >> 16) & 1023) as usize {
                self.flags |= PMAOVR;
                return;
            }
            self.packets.push(UsbPacket {
                position: now,
                endpoint,
                bytes: payload,
            });
            self.ep[i] = ((e ^ 0x40) & !0x30) | TX | 0x20;
        } else {
            let bytes: &[u8] = match &t {
                Token::Setup { data, .. } => data,
                Token::Out { data, .. } => data,
                _ => return,
            };
            let blocks = ((desc >> 26) & 31) as usize;
            let capacity = if desc >> 31 != 0 {
                (blocks + 1) * 32
            } else {
                blocks * 2
            };
            if bytes.len() > capacity || addr + bytes.len() > self.pma.len() {
                self.flags |= PMAOVR;
                return;
            }
            self.pma[addr..addr + bytes.len()].copy_from_slice(bytes);
            let n = i * 8 + 4;
            let d = (desc & !0x03ff0000) | ((bytes.len() as u32) << 16);
            self.pma[n..n + 4].copy_from_slice(&d.to_le_bytes());
            self.ep[i] = if setup {
                (e & 0x70f) | RX | SETUP | 0x6060
            } else {
                ((e ^ 0x4000) & !0x3800) | RX | 0x2000
            };
        }
    }
    fn istr(&self) -> u32 {
        for (i, e) in self.ep.iter().enumerate() {
            if e & (RX | TX) != 0 {
                return self.flags | 0x8000 | i as u32 | (u32::from(e & RX != 0) << 4);
            }
        }
        self.flags
    }
    fn reg(&self, o: u32) -> u32 {
        match o {
            0..=28 => self.ep[o as usize / 4],
            64 => self.cntr,
            68 => self.istr(),
            72 => u32::from(self.frame_number),
            76 => self.daddr,
            88 => self.bcdr,
            0x400..=0xbfc => {
                let p = o as usize - 0x400;
                u32::from_le_bytes(self.pma[p..p + 4].try_into().unwrap())
            }
            _ => 0,
        }
    }
}
impl Timed for UsbDrd {
    fn next_deadline(&self) -> Option<u64> {
        self.pending.as_ref().map(|p| p.due)
    }
    fn on_deadline(&mut self) -> Effects {
        if let Some(t) = self.pending.take() {
            self.complete(t);
        }
        Effects::default()
    }
}
impl Resettable for UsbDrd {
    fn reset(&mut self, _: u64) {
        *self = Self {
            hz: self.hz,
            kernel: self.kernel,
            apb: self.apb,
            supply: self.supply,
            ..Default::default()
        };
    }
}
impl IrqSource for UsbDrd {
    fn irq_level(&self) -> bool {
        self.connected() && self.cntr & self.istr() & 0xff80 != 0
    }
}
impl MmioDevice for UsbDrd {
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        access::check(o, a, 0xc00)?;
        Ok(access::extract(self.reg(o & !3), o, a.width))
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        self.peek(o, a)
    }
    fn write(&mut self, o: u32, v: u32, a: Access) -> Result<Effects, AccessError> {
        access::check(o, a, 0xc00)?;
        if !self.apb {
            return Ok(Effects::default());
        }
        let r = o & !3;
        let old = self.reg(r);
        let bits = access::payload(v, o, a.width);
        let lane = access::payload(!0, o, a.width);
        let next = old & !lane | bits;
        match r {
            0..=28 => {
                let flags = old & next & (RX | TX);
                let setup = if flags & RX != 0 { old & SETUP } else { 0 };
                self.ep[r as usize / 4] = next & 0x70f | flags | setup | ((old ^ bits) & 0x7070);
            }
            64 => {
                self.cntr = next & 0x8003ffbf;
                if next & 3 != 0 {
                    self.ep.fill(0);
                    self.daddr = 0;
                    self.flags = 0;
                    self.frame_number = 0;
                }
            }
            68 => self.flags &= !lane | bits,
            76 => self.daddr = next & 255,
            88 => self.bcdr = next & 0x800f,
            0x400..=0xbfc => {
                let p = r as usize - 0x400;
                self.pma[p..p + 4].copy_from_slice(&next.to_le_bytes());
            }
            _ => (),
        }
        if !self.connected() {
            self.pending = None;
        }
        Ok(Effects::default())
    }
    fn access_limitation(&self, o: u32, v: Option<u32>, _: Access) -> Option<AccessLimitation> {
        if !self.apb && v.is_some() {
            return Some(AccessLimitation::ClockDisabledWrite);
        }
        match o & !3 {
            64 if self.cntr >> 31 != 0 => Some(AccessLimitation::BitsNotModeled { bits: 1 << 31 }),
            72 if v.is_some() => Some(AccessLimitation::ReadOnlyWriteIgnored),
            0..=28 | 64 | 68 | 72 | 76 | 88 | 0x400..=0xbfc => None,
            _ => Some(AccessLimitation::RegisterNotModeled),
        }
    }
}
