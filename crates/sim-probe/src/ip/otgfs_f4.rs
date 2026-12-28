//! STM32F4 and STM32U585 OTG FS device-mode functional model.
//! Project-owned FIFO/endpoint state machine adapted from legacy ip/otgfs_f4.rs
//! at 4981cbc20f16e58e5753b6049dd592da37f1f3dc. Typed host transactions replace UART encoding.
//! No host/SOF/isochronous timing or PHY electrical model; reset/enumeration and
//! FIFO flush are immediate like the legacy model. FIFO capacity is not simulated.
use crate::{
    component::*,
    fabric::frame::{UsbHostEvent, UsbPacket},
};
use std::collections::{BTreeMap, VecDeque};
const GOTGCTL: u32 = 0x000;
const GAHBCFG: u32 = 0x008;
const GUSBCFG: u32 = 0x00c;
const GRSTCTL: u32 = 0x010;
const GINTSTS: u32 = 0x014;
const GINTMSK: u32 = 0x018;
const GRXSTSR: u32 = 0x01c;
const GRXSTSP: u32 = 0x020;
const GCCFG: u32 = 0x038;
const CID: u32 = 0x03c;
const DCFG: u32 = 0x800;
const DCTL: u32 = 0x804;
const DSTS: u32 = 0x808;
const DIEPMSK: u32 = 0x810;
const DOEPMSK: u32 = 0x814;
const DAINT: u32 = 0x818;
const DAINTMSK: u32 = 0x81c;
const DIEPEMPMSK: u32 = 0x834;
const PCGCCTL: u32 = 0xe00;

// GINTSTS bits
const CMOD: u32 = 1 << 0;

const RXFLVL: u32 = 1 << 4;
const NPTXFE: u32 = 1 << 5;
const USBRST: u32 = 1 << 12;
const ENUMDNE: u32 = 1 << 13;
const IEPINT: u32 = 1 << 18;
const OEPINT: u32 = 1 << 19;
const PTXFE: u32 = 1 << 26;
const GINTSTS_W1C: u32 = 0xf030_fc0a; // 31..28, 21, 20, 15..10, 3, 1

// endpoint control
const EPENA: u32 = 1 << 31;
const EPDIS: u32 = 1 << 30;
const SNAK: u32 = 1 << 27;
const CNAK: u32 = 1 << 26;
const STALL: u32 = 1 << 21;
const NAKSTS: u32 = 1 << 17;
const USBAEP: u32 = 1 << 15;
// endpoint interrupts
const XFRC: u32 = 1 << 0;
const EPDISD: u32 = 1 << 1;
const STUP: u32 = 1 << 3;
const ITTXFE: u32 = 1 << 4;
const TXFE: u32 = 1 << 7;

const MAX_EP: usize = 6;

/// One RX FIFO entry: status word (GRXSTSR layout) and its data.
#[derive(Clone, Debug)]
struct RxEntry {
    sts: u32,
    data: Vec<u8>,
    /// popping it sets DOEPINTx.STUP (SETUP completed) / XFRC (OUT completed)
    on_pop: u32,
}

#[derive(Clone, Debug, Default)]
struct InEp {
    ctl: u32,
    int: u32,
    tsiz: u32,
    /// bytes written into the TX FIFO, not yet sent
    fifo: Vec<u8>,
}

#[derive(Clone, Debug, Default)]
struct OutEp {
    ctl: u32,
    int: u32,
    tsiz: u32,
}

#[derive(Clone, Debug)]
pub struct OtgFs {
    regs: BTreeMap<u32, u32>,
    clk_on: bool,
    nep: usize,
    kernel: bool,
    supply: bool,
    gintsts: u32,
    inep: [InEp; MAX_EP],
    outep: [OutEp; MAX_EP],
    rxq: VecDeque<RxEntry>,
    /// data words of the popped entry still to be read through a FIFO window
    rx_data: VecDeque<u8>,
    /// IN packets taken by the host: (time, endpoint, bytes)
    packets: Vec<UsbPacket>,
    /// host-side events not yet in the peripheral log (injected outside a register access);
    /// flushed into the log at the next access
    logs: Vec<(u64, String)>,
}

impl Default for OtgFs {
    fn default() -> Self {
        Self::new()
    }
}
impl OtgFs {
    pub fn new() -> Self {
        Self::with_endpoints(4)
    }
    pub fn new_u5() -> Self {
        Self::with_endpoints(6)
    }
    fn with_endpoints(nep: usize) -> Self {
        let mut d = Self {
            nep,
            kernel: true,
            supply: true,
            regs: BTreeMap::new(),
            clk_on: true,
            gintsts: 0,
            inep: Default::default(),
            outep: Default::default(),
            rxq: VecDeque::new(),
            rx_data: VecDeque::new(),
            packets: Vec::new(),
            logs: Vec::new(),
        };
        d.reset_all();
        d
    }
    pub fn set_clock(&mut self, on: bool) {
        self.clk_on = on;
    }
    pub fn set_supply(&mut self, on: bool) {
        self.supply = on;
    }
    pub fn set_kernel(&mut self, on: bool) {
        self.kernel = on;
    }
    pub fn validate(&self, event: &UsbHostEvent) -> Result<(), &'static str> {
        if matches!(event, UsbHostEvent::Sof { .. }) {
            return Err("SOF input is not implemented for OTG FS");
        }
        if usize::from(event.endpoint()) >= self.nep {
            Err("endpoint absent on this OTG FS instance")
        } else {
            Ok(())
        }
    }
    pub fn take_log(&mut self) -> Vec<(u64, String)> {
        std::mem::take(&mut self.logs)
    }
    pub fn take_packets(&mut self) -> Vec<UsbPacket> {
        std::mem::take(&mut self.packets)
    }
    pub fn host_event(&mut self, at: u64, event: UsbHostEvent) -> Result<(), &'static str> {
        self.validate(&event)?;
        if let UsbHostEvent::Out { endpoint, data } = &event {
            let ep = usize::from(*endpoint);
            // EP0 shares its IN maximum packet size (RM0090 DOEPCTL0.MPSIZ).
            let ctl = if ep == 0 {
                self.inep[0].ctl
            } else {
                self.outep[ep].ctl
            };
            if data.len() > self.mps(ep, ctl) {
                return Err("USB OUT packet exceeds endpoint maximum packet size");
            }
        }
        let mut log = Vec::new();
        self.host_event_inner(at, event, &mut log);
        self.logs.extend(log.into_iter().map(|text| (at, text)));
        Ok(())
    }
    /// RM0090 34.16 common register image, with the U585 overrides below.
    fn reset_all(&mut self) {
        self.regs.clear();
        for (o, v) in [
            (GOTGCTL, 0x0001_0000),
            (GUSBCFG, 0x0000_1440),
            (0x024, 0x0000_0200), // GRXFSIZ
            (0x028, 0x0000_0200), // DIEPTXF0
            (0x02c, 0x0008_0200), // HNPTXSTS
            (CID, 0x0000_1200),
            (0x100, 0x0200_0400), // HPTXFSIZ
            (0x104, 0x0200_0400),
            (0x108, 0x0200_0400),
            (0x10c, 0x0200_0400), // DIEPTXF1..3
            (DCFG, 0x0220_0000),
            (DSTS, 0x0000_0010),
        ] {
            self.regs.insert(o, v);
        }
        if self.nep == 6 {
            // STM32U585.svd OTG_FS: device starts disconnected.
            self.regs.insert(CID, 0x3000);
            self.regs.insert(DCTL, 2);
            self.regs.insert(0x28, 0x0200_0200);
            for n in 1..6 {
                self.regs.insert(0x100 + 4 * n, 0x0200_0200 + n * 0x200);
            }
        }
        self.gintsts = 0x0400_0020 & !CMOD;
        self.core_soft_reset();
    }
    /// CSRST: device state machines and FIFOs; GINTSTS interrupt bits kept (34.16.3).
    fn core_soft_reset(&mut self) {
        self.inep = Default::default();
        self.outep = Default::default();
        if self.nep == 6 {
            self.outep[0].ctl = USBAEP;
        }
        // DIEPINTx reset 0x0000_0080 = TXFE, computed from the (empty) FIFO in `in_int`
        self.rxq.clear();
        self.rx_data.clear();
    }
    fn reg(&self, off: u32) -> u32 {
        *self.regs.get(&off).unwrap_or(&0)
    }
    fn connected(&self) -> bool {
        self.clk_on
            && self.kernel
            && self.supply
            && self.reg(GCCFG) & (1 << 16) != 0
            && self.reg(DCTL) & (1 << 1) == 0
    }
    fn daint(&self) -> u32 {
        let (im, om, em) = (self.reg(DIEPMSK), self.reg(DOEPMSK), self.reg(DIEPEMPMSK));
        let mut v = 0;
        for n in 0..self.nep {
            // IN: interrupt bits masked by DIEPMSK; TXFE masked by DIEPEMPMSK bit n instead
            let mask = (im & !TXFE) | if em & (1 << n) != 0 { TXFE } else { 0 };
            if self.in_int(n) & mask != 0 {
                v |= 1 << n;
            }
            if self.outep[n].int & om != 0 {
                v |= 1 << (16 + n);
            }
        }
        v
    }
    /// DIEPINTx with TXFE (read only: the endpoint FIFO is empty).
    fn in_int(&self, n: usize) -> u32 {
        let e = &self.inep[n];
        (e.int & !TXFE) | if e.fifo.is_empty() { TXFE } else { 0 }
    }
    fn gintsts(&self) -> u32 {
        let mut v = (self.gintsts & !(RXFLVL | IEPINT | OEPINT | CMOD)) | NPTXFE | PTXFE;
        if !self.rxq.is_empty() {
            v |= RXFLVL;
        }
        let d = self.daint() & self.reg(DAINTMSK);
        if d & 0xffff != 0 {
            v |= IEPINT;
        }
        if d >> 16 != 0 {
            v |= OEPINT;
        }
        v
    }
    fn irq_asserted(&self) -> bool {
        self.reg(GAHBCFG) & 1 != 0 && self.gintsts() & self.reg(GINTMSK) != 0
    }
    fn ep_off(&self, off: u32) -> Option<(bool, usize, u32)> {
        let size = self.nep as u32 * 0x20;
        match off {
            o if (0x900..0x900 + size).contains(&o) => {
                Some((true, ((off - 0x900) / 0x20) as usize, (off - 0x900) % 0x20))
            }
            o if (0xb00..0xb00 + size).contains(&o) => {
                Some((false, ((off - 0xb00) / 0x20) as usize, (off - 0xb00) % 0x20))
            }
            _ => None,
        }
    }

    fn push_rx(&mut self, ep: u8, pktsts: u32, data: Vec<u8>, on_pop: u32) {
        let sts = (pktsts << 17) | ((data.len() as u32 & 0x7ff) << 4) | ep as u32;
        self.rxq.push_back(RxEntry { sts, data, on_pop });
    }
    fn mps(&self, n: usize, ctl: u32) -> usize {
        if n == 0 {
            // DIEPCTL0 / DOEPCTL0 MPSIZ: 00 = 64, 01 = 32, 10 = 16, 11 = 8 bytes
            [64, 32, 16, 8][(ctl & 3) as usize]
        } else {
            (ctl & 0x7ff) as usize
        }
    }

    fn host_event_inner(&mut self, at: u64, event: UsbHostEvent, log: &mut Vec<String>) {
        let ep = usize::from(event.endpoint());
        if !self.connected() {
            log.push(format!(
                "{at:>10} {:<10} host event ignored: device not connected",
                "OTG_FS"
            ));
            return;
        }
        match event {
            UsbHostEvent::Sof { .. } => unreachable!("validated by host_event"),
            UsbHostEvent::Reset => {
                // USB reset: endpoint state as after a reset of the bus side (34.17.5)
                for e in self.outep.iter_mut() {
                    e.ctl |= NAKSTS;
                }
                let dsts = (self.reg(DSTS) & !0x6) | (0b11 << 1); // ENUMSPD = full speed (48 MHz PHY)
                self.regs.insert(DSTS, dsts);
                self.gintsts |= USBRST | ENUMDNE;
                log.push(format!(
                    "{at:>10} {:<10} host: bus reset, enumerated full speed",
                    "OTG_FS"
                ));
            }
            UsbHostEvent::Setup { data, .. } => {
                // RM0090: SETUP is accepted despite STALL/NAK and clears the
                // control endpoint's halt state; unrelated endpoints are untouched.
                if ep == 0 || self.inep[ep].ctl & (3 << 18) == 0 {
                    self.inep[ep].ctl &= !STALL;
                }
                if ep == 0 || self.outep[ep].ctl & (3 << 18) == 0 {
                    self.outep[ep].ctl &= !STALL;
                }
                let data = data.to_vec();
                // STUPCNT decremented (saturating), PKTCNT / XFRSIZ not touched by SETUP
                let t = self.outep[ep].tsiz;
                let cnt = (t >> 29) & 3;
                self.outep[ep].tsiz = (t & !(3 << 29)) | (cnt.saturating_sub(1) << 29);
                log.push(format!(
                    "{at:>10} {:<10} host: SETUP ep{ep} {}",
                    "OTG_FS",
                    hex(&data)
                ));
                self.push_rx(ep as u8, 0b0110, data, 0);
                self.push_rx(ep as u8, 0b0100, vec![], STUP);
            }
            UsbHostEvent::Out { data, .. } => {
                let e = &self.outep[ep];
                if e.ctl & STALL != 0 && e.ctl & (3 << 18) != 1 << 18 {
                    log.push(format!("{at:>10} OTG_FS     host: OUT ep{ep} STALL"));
                    return;
                }
                if e.ctl & EPENA == 0 || e.ctl & NAKSTS != 0 {
                    log.push(format!("{at:>10} {:<10} host: OUT ep{ep} {} bytes NAKed (endpoint not enabled / NAK)", "OTG_FS", data.len()));
                    return;
                }
                let t = e.tsiz;
                let pkt = ((t >> 19) & 0x3ff).saturating_sub(1);
                let size = (t & 0x7ffff).saturating_sub(data.len() as u32);
                self.outep[ep].tsiz = (t & !0x1fff_ffff) | (pkt << 19) | size;
                log.push(format!(
                    "{at:>10} {:<10} host: OUT ep{ep} {}",
                    "OTG_FS",
                    hex(&data)
                ));
                self.push_rx(ep as u8, 0b0010, data, 0);
                if pkt == 0 {
                    self.push_rx(ep as u8, 0b0011, vec![], XFRC);
                }
            }
            UsbHostEvent::In { .. } => {
                let e = &self.inep[ep];
                // STALL outranks NAK/readiness. Do not drain the FIFO, change
                // transfer counters, or synthesize XFRC/ITTXFE on this path.
                if e.ctl & STALL != 0 && e.ctl & (3 << 18) != 1 << 18 {
                    log.push(format!("{at:>10} OTG_FS     host: IN ep{ep} STALL"));
                    return;
                }
                let mps = self.mps(ep, e.ctl);
                let xfr = (e.tsiz & 0x7ffff) as usize;
                let want = xfr.min(mps);
                if e.ctl & EPENA == 0 || e.ctl & NAKSTS != 0 || e.fifo.len() < want {
                    let have = e.fifo.len();
                    self.inep[ep].int |= ITTXFE;
                    log.push(format!("{at:>10} {:<10} host: IN ep{ep} NAKed (endpoint not enabled, NAK set or packet not complete: {have} of {want} bytes)", "OTG_FS"));
                    return;
                }
                let pkt: Vec<u8> = self.inep[ep].fifo.drain(..want).collect();
                let t = self.inep[ep].tsiz;
                let pktcnt = ((t >> 19) & 0x3ff).saturating_sub(1);
                self.inep[ep].tsiz = (t & !0x1fff_ffff) | (pktcnt << 19) | (xfr - want) as u32;
                log.push(format!(
                    "{at:>10} {:<10} host: IN ep{ep} <- {} bytes {}",
                    "OTG_FS",
                    pkt.len(),
                    hex(&pkt)
                ));
                self.packets.push(UsbPacket {
                    position: at,
                    endpoint: ep as u8,
                    bytes: pkt,
                });
                if pktcnt == 0 {
                    self.inep[ep].ctl &= !EPENA;
                    self.inep[ep].int |= XFRC;
                }
            }
        }
    }

    fn read_fifo(&mut self) -> u32 {
        let mut v = 0u32;
        for k in 0..4 {
            v |= (self.rx_data.pop_front().unwrap_or(0) as u32) << (8 * k);
        }
        v
    }
    fn write_ep_ctl(&mut self, is_in: bool, n: usize, v: u32) {
        let old = if is_in {
            self.inep[n].ctl
        } else {
            self.outep[n].ctl
        };
        let mut c = (v & !(EPDIS | SNAK | CNAK | (1 << 28) | (1 << 29))) & !NAKSTS | (old & NAKSTS);
        if v & SNAK != 0 {
            c |= NAKSTS;
        }
        if v & CNAK != 0 {
            c &= !NAKSTS;
        }
        if n == 0 {
            c |= USBAEP;
        }
        if n == 0 || old & (3 << 18) == 0 {
            c |= old & STALL; // control endpoint STALL is set-only until SETUP/reset
        }
        if v & EPDIS != 0 && old & EPENA != 0 {
            c &= !EPENA;
            if is_in {
                self.inep[n].int |= EPDISD
            } else {
                self.outep[n].int |= EPDISD
            }
        }
        if is_in {
            self.inep[n].ctl = c;
        } else {
            self.outep[n].ctl = c;
        }
    }
    fn write_word(&mut self, off: u32, v: u32, now: u64) {
        match off {
            GRSTCTL => {
                if v & 1 != 0 {
                    self.core_soft_reset();
                    self.logs
                        .push((now, "core soft reset (completes at once)".into()));
                }
                if v & (1 << 4) != 0 {
                    self.rxq.clear();
                    self.rx_data.clear();
                }
                if v & (1 << 5) != 0 {
                    let num = (v >> 6) & 0x1f;
                    for (n, e) in self.inep.iter_mut().enumerate() {
                        if num == 0x10 || num as usize == n {
                            e.fifo.clear();
                        }
                    }
                }
                // CSRST / RXFFLSH / TXFFLSH self-clear at once; TXFNUM kept
                self.regs.insert(GRSTCTL, v & 0x7c0);
            }
            GINTSTS => self.gintsts &= !(v & GINTSTS_W1C),
            GUSBCFG => {
                self.regs.insert(off, v);
            }
            PCGCCTL => {
                self.regs.insert(off, v);
            }
            GRXSTSR | GRXSTSP | DAINT | DSTS | CID => {} // read only
            0x1000..=0x3ffff => {
                let n = ((off - 0x1000) / 0x1000) as usize;
                if n < self.nep {
                    self.inep[n].fifo.extend_from_slice(&v.to_le_bytes());
                    // a packet never exceeds what DIEPTSIZ announces: trim the padding of the
                    // last word (the core counts bytes from XFRSIZ, 34.17.6)
                    let want = (self.inep[n].tsiz & 0x7ffff) as usize;
                    if self.inep[n].fifo.len() > want
                        && want > 0
                        && self.inep[n].fifo.len() - want < 4
                    {
                        self.inep[n].fifo.truncate(want);
                    }
                }
            }
            o => match self.ep_off(o) {
                Some((is_in, n, r)) => match (is_in, r) {
                    (_, 0x00) => self.write_ep_ctl(is_in, n, v),
                    (true, 0x08) => self.inep[n].int &= !(v & !TXFE),
                    (false, 0x08) => self.outep[n].int &= !v,
                    (true, 0x10) => self.inep[n].tsiz = v,
                    (false, 0x10) => self.outep[n].tsiz = v,
                    _ => {
                        self.regs.insert(o, v);
                    }
                },
                None => {
                    if o == DCTL {
                        // CGINAK / SGINAK / CGONAK / SGONAK (bits 7..10) are write-only actions
                        self.regs.insert(o, v & !0x780);
                    } else {
                        self.regs.insert(o, v);
                    }
                }
            },
        }
    }

    fn register_value(&self, off: u32) -> u32 {
        match off {
            GRSTCTL => 0x80000000 | (self.reg(GRSTCTL) & 0x7c0),
            GINTSTS => self.gintsts(),
            GRXSTSR | GRXSTSP => self.rxq.front().map_or(0, |e| e.sts),
            DAINT => self.daint(),
            0x1000..=0x3ffff => 0,
            o => match self.ep_off(o) {
                Some((is_in, n, r)) => match (is_in, r) {
                    (true, 0) => self.inep[n].ctl,
                    (true, 8) => self.in_int(n),
                    (true, 0x10) => self.inep[n].tsiz,
                    (true, 0x18) => 0x200,
                    (false, 0) => self.outep[n].ctl,
                    (false, 8) => self.outep[n].int,
                    (false, 0x10) => self.outep[n].tsiz,
                    _ => self.reg(o),
                },
                None => self.reg(o),
            },
        }
    }
    fn read_word(&mut self, off: u32) -> u32 {
        match off {
            GRXSTSP => match self.rxq.pop_front() {
                Some(e) => {
                    let n = (e.sts & 15) as usize;
                    self.outep[n].int |= e.on_pop;
                    if e.on_pop & XFRC != 0 {
                        self.outep[n].ctl &= !EPENA;
                    }
                    self.rx_data = e.data.into();
                    e.sts
                }
                None => 0,
            },
            0x1000..=0x3ffff => self.read_fifo(),
            _ => self.register_value(off),
        }
    }
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|x| format!("{x:02x}")).collect()
}
impl IrqSource for OtgFs {
    fn irq_level(&self) -> bool {
        self.clk_on && self.irq_asserted()
    }
}
impl Resettable for OtgFs {
    fn reset(&mut self, _: u64) {
        self.reset_all();
    }
}
impl MmioDevice for OtgFs {
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        super::access::check(o, a, 0x40000)?;
        if self.nep == 6 && !self.clk_on {
            return Ok(0);
        }
        Ok(super::access::extract(
            self.register_value(o & !3),
            o,
            a.width,
        ))
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        super::access::check(o, a, 0x40000)?;
        if self.nep == 6 && !self.clk_on {
            return Ok(0);
        }
        Ok(super::access::extract(self.read_word(o & !3), o, a.width))
    }
    fn write(&mut self, o: u32, v: u32, a: Access) -> Result<Effects, AccessError> {
        super::access::check(o, a, 0x40000)?;
        if self.clk_on {
            self.write_word(o & !3, super::access::payload(v, o, a.width), a.position);
        }
        Ok(Effects::default())
    }
    fn access_limitation(&self, o: u32, value: Option<u32>, a: Access) -> Option<AccessLimitation> {
        let offset = o & !3;
        if value.is_some() && !self.clk_on {
            return Some(AccessLimitation::ClockDisabledWrite);
        }
        if let Some(v) = value {
            let v = super::access::payload(v, o, a.width);
            let bits = match offset {
                GUSBCFG => (v ^ 0x1440) & ((1 << 29) | (1 << 8) | (1 << 9)),
                PCGCCTL => v & 3,
                _ => 0,
            };
            if bits != 0 {
                return Some(AccessLimitation::BitsNotModeled { bits });
            }
        }
        let known = matches!(offset,0x000..=0x03c|0x100..=0x10c|DCFG|DCTL|DSTS|DIEPMSK|DOEPMSK|DAINT|DAINTMSK|DIEPEMPMSK|PCGCCTL)
            || (0x104..0x100 + 4 * self.nep as u32).contains(&offset)
            || self.ep_off(offset).is_some()
            || (offset >= 0x1000 && (value.is_none() || offset < 0x1000 * (1 + self.nep as u32)));
        (!known).then_some(AccessLimitation::RegisterNotModeled)
    }
}
