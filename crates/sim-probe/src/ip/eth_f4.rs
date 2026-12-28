//! F4 MAC functional engine. Normal descriptors are walked one bus transaction
//! at a time; line completion and final OWN writeback are separate transitions.
//! Algorithms/register rules: legacy ip/eth_f4.rs at
//! 4981cbc20f16e58e5753b6049dd592da37f1f3dc. Not cycle-accurate RMII electricity.
#[path = "eth_qos.rs"]
mod qos;
pub use super::eth_smi::EthSignal;
use super::eth_smi::Smi;
use super::{
    eth_dma::{RxDma, RxOutcome, TxDma, TxOutcome},
    eth_frame,
    gpdma::DmaOperation,
};
use crate::fabric::digital::Drive;
use crate::{
    component::*,
    fabric::frame::{EthernetFault, EthernetFrame, EthernetPacket, LinkSpeed, PhyLine},
    parts::lan8742a::Regs,
};
use qos::Qos;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum EthWarning {
    UnknownMdio,
    RmiiPath,
    DuplexMismatch,
    SlowPins,
}
impl EthWarning {
    pub fn legacy_kind(self) -> &'static str {
        match self {
            Self::UnknownMdio => "partial_model",
            Self::RmiiPath => "rmii_path",
            Self::DuplexMismatch => "rmii_path",
            Self::SlowPins => "rmii_pin_speed",
        }
    }
}
// RM0090: implemented MMC counters and their interrupt-status bits.
const MMC_COUNTERS: [(u32, u32, u32); 6] = [
    (0x14c, 0x108, 1 << 14),
    (0x150, 0x108, 1 << 15),
    (0x168, 0x108, 1 << 21),
    (0x194, 0x104, 1 << 5),
    (0x198, 0x104, 1 << 6),
    (0x1c4, 0x104, 1 << 17),
];
const BMR: u32 = 0x1000;
const TPDR: u32 = 0x1004;
const RPDR: u32 = 0x1008;
const RDLAR: u32 = 0x100c;
const TDLAR: u32 = 0x1010;
const SR: u32 = 0x1014;
const OMR: u32 = 0x1018;
const IER: u32 = 0x101c;
const MFBOCR: u32 = 0x1020;
const CHTDR: u32 = 0x1048;
const CHRDR: u32 = 0x104c;
const CHTBAR: u32 = 0x1050;
const CHRBAR: u32 = 0x1054;
const NORMAL: u32 = 1 | 4 | 64 | (1 << 14);
const ABNORMAL: u32 = 2 | 8 | 16 | 32 | 128 | 256 | 512 | 1024 | 8192;
const NIS: u32 = 1 << 16;
const AIS: u32 = 1 << 15;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhyMode {
    None,
    Internal { address: u8, link_up: bool },
    Pins,
}
/// Resolved board connectivity; produced by Fabric, not a guessed PHY name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RmiiPath {
    pub slow_outputs: u8,
    pub selected: bool,
    pub tx_clock: bool,
    pub rx_clock: bool,
    pub wired: [bool; 7],
    pub phy: Option<PhyLine>,
}
/// A wire event is sampled at the first HCLK edge at or after its due time.
/// Store the subcycle distance *before* that edge so a second PLL change
/// cannot accumulate the rounding from the first conversion.
#[derive(Clone, Copy, Debug, Default)]
struct WireEdge {
    pos: u64,
    early: Option<(u128, u128)>,
}
impl From<u64> for WireEdge {
    fn from(pos: u64) -> Self {
        Self { pos, early: None }
    }
}
impl WireEdge {
    fn rebase(&mut self, now: u64, old: u64, new: u64) -> Option<()> {
        if self.pos <= now {
            return Some(());
        }
        let (num, den) = self.early.unwrap_or((0, 1));
        let n = u128::from(self.pos - now)
            .checked_mul(den)?
            .checked_sub(num)?
            .checked_mul(new.into())?;
        let d = den.checked_mul(old.into())?;
        let cycles = n.div_ceil(d);
        self.pos = now.checked_add(u64::try_from(cycles).ok()?)?;
        let rem = n % d;
        self.early = if rem == 0 {
            None
        } else {
            let (mut a, mut b) = (d, d - rem);
            while b != 0 {
                (a, b) = (b, a % b);
            }
            Some(((d - rem) / a, d / a))
        };
        Some(())
    }
}
#[derive(Clone, Debug)]
struct RxLine {
    end: WireEdge,
    bytes: Vec<u8>,
    fault: EthernetFault,
    looped: bool,
}
#[derive(Clone, Debug)]
struct TxBusy {
    descriptor: u32,
    status: u32,
    interrupt: bool,
    bytes: Vec<u8>,
    end: Option<WireEdge>,
    ready: bool,
}
#[derive(Clone, Debug)]
pub struct Eth {
    qos: Option<Qos>,
    notes: Vec<(u64, EthWarning)>,
    warned: BTreeSet<EthWarning>,
    smi: Option<Smi>,
    mdio_input: Option<bool>,
    mode: PhyMode,
    phy: Option<Regs>,
    path: RmiiPath,
    regs: BTreeMap<u32, u32>,
    pub(crate) legacy_mmc: bool,
    clock: bool,
    hz: u64,
    now: u64,
    tx: Option<TxDma>,
    rx: Option<RxDma>,
    busy: Option<TxBusy>,
    tx_suspended: bool,
    rx_suspended: bool,
    rx_refetch: bool,
    rx_dequeued: bool,
    rx_line: VecDeque<RxLine>,
    rx_free: WireEdge,
    tx_free: WireEdge,
    rx_fifo: VecDeque<(Vec<u8>, u32)>,
    fifo_bytes: usize,
    mfc: u32,
    mfa: u32,
    sr_pending: bool,
    time_exhausted: bool,
    packets: Vec<EthernetPacket>,
    logs: Vec<(u64, String)>,
}
impl Eth {
    pub fn new(mode: PhyMode) -> Self {
        let phy = if let PhyMode::Internal { link_up, .. } = mode {
            Some(Regs::new(link_up))
        } else {
            None
        };
        let mut e = Self {
            qos: None,
            notes: Vec::new(),
            warned: BTreeSet::new(),
            smi: None,
            mdio_input: None,
            mode,
            phy,
            path: RmiiPath::default(),
            regs: BTreeMap::new(),
            legacy_mmc: false,
            clock: true,
            hz: 16_000_000,
            now: 0,
            tx: None,
            rx: None,
            busy: None,
            tx_suspended: false,
            rx_suspended: false,
            rx_refetch: false,
            rx_dequeued: false,
            rx_line: VecDeque::new(),
            rx_free: 0.into(),
            tx_free: 0.into(),
            rx_fifo: VecDeque::new(),
            fifo_bytes: 0,
            mfc: 0,
            mfa: 0,
            sr_pending: false,
            time_exhausted: false,
            packets: Vec::new(),
            logs: Vec::new(),
        };
        e.soft_reset();
        e
    }
    fn reg(&self, o: u32) -> u32 {
        *self.regs.get(&o).unwrap_or(&0)
    }
    fn mmc_count(&mut self, counter: u32, status: u32, bit: u32) {
        if self.legacy_mmc || self.reg(0x100) & 8 != 0 {
            return;
        }
        let old = self.reg(counter);
        let value = if self.reg(0x100) & 2 != 0 {
            old.saturating_add(1)
        } else {
            old.wrapping_add(1)
        };
        self.regs.insert(counter, value);
        if matches!(value, 0x80000000 | u32::MAX) {
            self.regs.insert(status, self.reg(status) | bit);
        }
    }
    fn flag(&mut self, f: u32) {
        if let Some(q) = self.qos.as_mut() {
            q.flag(f);
            return;
        }
        self.regs.insert(SR, self.reg(SR) | f);
    }
    fn soft_reset(&mut self) {
        if self.qos.is_some() {
            self.qos = Some(Qos::default());
            self.rx_line.clear();
            self.tx_free = self.now.into();
            self.rx_free = self.now.into();
        }
        self.smi = None;
        self.regs.clear();
        for (o, v) in [
            (0, 0x8000),
            (0x40, 0x8000ffff),
            (0x44, u32::MAX),
            (0x48, 65535),
            (0x4c, u32::MAX),
            (0x50, 65535),
            (0x54, u32::MAX),
            (0x58, 65535),
            (0x5c, u32::MAX),
            (0x700, 0x2000),
            (BMR, 0x20100),
        ] {
            self.regs.insert(o, v);
        }
        self.tx = None;
        self.rx = None;
        self.busy = None;
        self.tx_suspended = false;
        self.rx_suspended = false;
        self.rx_refetch = false;
        self.rx_dequeued = false;
        self.rx_fifo.clear();
        self.fifo_bytes = 0;
        self.mfc = 0;
        self.mfa = 0;
    }
    pub fn set_clock(&mut self, on: bool, hz: u64, now: u64) {
        if on && !self.clock {
            if let Some(s) = &mut self.smi {
                s.resume(now);
                self.time_exhausted |= s.due.is_none();
            }
        }
        if hz != self.hz && hz != 0 {
            let busy = self.busy.iter_mut().filter_map(|b| b.end.as_mut());
            for edge in busy
                .chain(self.rx_line.iter_mut().map(|r| &mut r.end))
                .chain([&mut self.rx_free, &mut self.tx_free])
            {
                if edge.rebase(now, self.hz, hz).is_none() {
                    self.time_exhausted = true;
                    *edge = u64::MAX.into();
                }
            }
        }
        self.clock = on;
        self.hz = hz.max(1);
        self.now = now;
        self.update();
    }
    pub fn set_path(&mut self, path: RmiiPath, now: u64) {
        self.path = path;
        self.now = now;
        self.update();
    }
    pub fn drive(&self, signal: EthSignal) -> Drive {
        if !self.clock || self.mode != PhyMode::Pins {
            return Drive::HighZ;
        }
        self.smi
            .as_ref()
            .map(|s| s.drive(signal))
            .unwrap_or(match signal {
                EthSignal::Mdc => Drive::Low,
                _ => Drive::HighZ,
            })
    }
    pub fn mdio_input(&mut self, input: Option<bool>) {
        self.mdio_input = input;
    }
    fn note(&mut self, kind: EthWarning) {
        if self.warned.insert(kind) {
            self.notes.push((self.now, kind));
            self.logs.push((
                self.now,
                match kind {
                    EthWarning::UnknownMdio => {
                        "unrouted/floating/conflicting MDIO: legacy sample-one continuation".into()
                    }
                    EthWarning::RmiiPath => format!("RMII unavailable: {:?}", self.path),
                    EthWarning::DuplexMismatch => "MAC/PHY duplex mismatch; frames continue, collisions/carrier sense are not modelled".into(),
                    EthWarning::SlowPins => format!("RMII output mask {:02x} has OSPEEDR below 10; frames continue without an electrical edge-rate model",self.path.slow_outputs),
                },
            ));
        }
    }
    pub fn take_notes(&mut self) -> Vec<(u64, EthWarning)> {
        std::mem::take(&mut self.notes)
    }
    fn port_notes(&mut self) {
        if self.mode != PhyMode::Pins {
            return;
        }
        if self
            .path
            .phy
            .and_then(|p| p.mode)
            .is_some_and(|m| m.full_duplex != (self.reg(0) & (1 << 11) != 0))
        {
            self.note(EthWarning::DuplexMismatch);
        }
        if self.path.slow_outputs != 0 {
            self.note(EthWarning::SlowPins);
        }
    }
    pub fn take_packets(&mut self) -> Vec<EthernetPacket> {
        std::mem::take(&mut self.packets)
    }
    pub fn take_log(&mut self) -> Vec<(u64, String)> {
        std::mem::take(&mut self.logs)
    }
    pub fn take_time_exhausted(&mut self) -> bool {
        std::mem::take(&mut self.time_exhausted)
    }
    fn mac_rate(&self) -> u32 {
        if self.reg(0) & (1 << 14) != 0 {
            100
        } else {
            10
        }
    }
    fn rx_rate(&self) -> u32 {
        if self.mode == PhyMode::Pins {
            self.path
                .phy
                .and_then(|p| p.mode)
                .map(|m| match m.speed {
                    LinkSpeed::Mbps10 => 10,
                    LinkSpeed::Mbps100 => 100,
                })
                .unwrap_or(self.mac_rate())
        } else {
            self.mac_rate()
        }
    }
    fn clock_present(&self, rx: bool) -> bool {
        self.mode != PhyMode::Pins
            || (self.path.selected
                && self.path.wired[0]
                && if rx {
                    self.path.rx_clock
                } else {
                    self.path.tx_clock
                }
                && self.path.phy.is_some_and(|p| p.ref_clock))
    }
    fn path_passes(&self, rx: bool, looped: bool) -> bool {
        if self.mode != PhyMode::Pins {
            return true;
        }
        if !self.clock_present(rx) {
            return false;
        }
        let Some(p) = self.path.phy else {
            return false;
        };
        if p.isolated
            || !if rx {
                self.path.wired[1..4].iter().all(|x| *x)
            } else {
                self.path.wired[4..].iter().all(|x| *x)
            }
        {
            return false;
        }
        if looped || (!rx && p.loopback) {
            return true;
        }
        if rx && p.loopback {
            return false;
        }
        p.mode.is_some_and(|m| match m.speed {
            LinkSpeed::Mbps10 => self.mac_rate() == 10,
            LinkSpeed::Mbps100 => self.mac_rate() == 100,
        })
    }
    fn after_bits(&mut self, start: u64, bits: u64, rate: u32) -> Option<u64> {
        let n = (u128::from(bits) * u128::from(self.hz)).div_ceil(u128::from(rate) * 1_000_000);
        let end = u64::try_from(n).ok().and_then(|n| start.checked_add(n));
        self.time_exhausted |= end.is_none();
        end
    }
    fn schedule_tx(&mut self) {
        if self.busy.is_some() && !self.clock_present(false) {
            self.note(EthWarning::RmiiPath);
        }
        if self
            .busy
            .as_ref()
            .is_none_or(|b| b.end.is_some() || b.ready)
            || !self.clock_present(false)
        {
            return;
        }
        let b = self.busy.as_ref().unwrap();
        let bits = 64 + (b.bytes.len() as u64 + 4) * 8;
        let start = self.now.max(self.tx_free.pos);
        let rate = self.mac_rate();
        let Some(end) = self.after_bits(start, bits, rate) else {
            return;
        };
        let gap = 96 - 8 * u64::from((self.reg(0) >> 17) & 7);
        let gap = if self.reg(0) & (1 << 11) != 0 {
            gap
        } else {
            gap.max(64)
        };
        self.tx_free = self.after_bits(end, gap, rate).unwrap_or(u64::MAX).into();
        self.busy.as_mut().unwrap().end = Some(end.into());
    }
    pub fn inject(&mut self, at: u64, frame: EthernetFrame) {
        let rate = self.rx_rate();
        let start = at.max(self.rx_free.pos);
        let Some(end) = self.after_bits(start, 64 + (frame.bytes().len() as u64 + 4) * 8, rate)
        else {
            return;
        };
        self.rx_free = self.after_bits(end, 96, rate).unwrap_or(u64::MAX).into();
        self.rx_line.push_back(RxLine {
            end: end.into(),
            bytes: frame.bytes().to_vec(),
            fault: frame.fault(),

            looped: false,
        });
    }
    fn receive(&mut self, f: RxLine) {
        if !self.path_passes(true, f.looped) {
            self.note(EthWarning::RmiiPath);
            self.logs
                .push((f.end.pos, "rx lost: RMII path unavailable".into()));
            return;
        }
        if !self.clock || self.reg(0) & 4 == 0 {
            self.logs
                .push((f.end.pos, "rx dropped: receiver off".into()));
            return;
        }
        if !f.looped {
            self.port_notes();
        }
        let mut bytes = f.bytes;
        let n = bytes.len();
        let mut fcs = eth_frame::crc32(&bytes);
        let mut status = 0;
        match f.fault {
            EthernetFault::None => {}
            EthernetFault::BadFcs => {
                let mask = u32::MAX;

                fcs ^= mask;
                status |= 0x8002;
            }
            EthernetFault::PhyReceiveError => {
                bytes[n / 2] ^= 255;
                status |= 0x8002;
            }
        }
        if status != 0 {
            self.mmc_count(0x194, 0x104, 1 << 5);
        }
        let omr = self.reg(OMR);
        if n + 4 < 64 && omr & 64 == 0 {
            self.mfa = self.mfa.saturating_add(1);
            return;
        }
        if status != 0 && omr & 128 == 0 {
            return;
        }
        let addrs = [0, 1, 2, 3].map(|i| (self.reg(0x40 + 8 * i), self.reg(0x44 + 8 * i)));
        let (pass, da, sa) =
            eth_frame::filter(&bytes, self.reg(4), (self.reg(8), self.reg(12)), &addrs);
        if !pass {
            return;
        }
        if status == 0 && n + 4 >= 64 && bytes[0] & 1 == 0 {
            self.mmc_count(0x1c4, 0x104, 1 << 17);
        }
        status |= if da { 1 << 30 } else { 0 } | if sa { 1 << 13 } else { 0 };
        if self.reg(0) & (1 << 10) != 0 {
            let c = eth_frame::rx_check(&bytes);
            status |= c;
            if c & 32 != 0 && c & 129 != 0 && omr & ((1 << 26) | 128) == 0 {
                return;
            }
        } else if n >= 14 && u16::from_be_bytes([bytes[12], bytes[13]]) >= 0x600 {
            status |= 32;
        }
        if self.fifo_bytes + n + 4 > 2048 {
            self.mfa = self.mfa.saturating_add(1);
            self.flag(16);
            return;
        }
        bytes.extend_from_slice(&fcs.to_le_bytes());
        self.fifo_bytes += bytes.len();
        self.rx_fifo.push_back((bytes, status));
        if self.rx_suspended {
            self.rx_refetch = true;
        }
    }
    fn update(&mut self) {
        if self.sr_pending {
            let ready = self.clock && self.clock_present(false) && self.clock_present(true);
            if let Some(q) = &mut self.qos {
                if !ready {
                    q.reset_due = None;
                } else if q.reset_due.is_none() {
                    q.reset_due = self.now.checked_add(4);
                }
            } else if ready {
                self.sr_pending = false;
            }
        }
        self.schedule_tx();
    }
    fn tx_running(&self) -> bool {
        self.clock && self.reg(OMR) & (1 << 13) != 0 && !self.tx_suspended && self.busy.is_none()
    }
    fn rx_ready(&self) -> bool {
        self.clock
            && self.reg(OMR) & 2 != 0
            && (!self.rx_suspended || self.rx_refetch)
            && !self.rx_fifo.is_empty()
    }
    pub fn dma_plan(&self) -> Option<DmaOperation> {
        if !self.clock {
            return None;
        }
        if let Some(b) = &self.busy {
            if b.ready {
                return Some(DmaOperation::Write {
                    address: b.descriptor,
                    width: 4,
                    value: b.status,
                });
            }
        }
        if self.qos.is_some() {
            return self.qos_plan();
        }
        if let Some(tx) = &self.tx {
            return tx.plan();
        }
        if let Some(rx) = &self.rx {
            return rx.plan();
        }
        (self.tx_running() || self.rx_ready()).then_some(DmaOperation::Boundary)
    }
    fn bus_error(&mut self, address: u32) {
        self.flag(1 << 13);
        self.regs.insert(OMR, self.reg(OMR) & !((1 << 13) | 2));
        self.tx = None;
        self.rx = None;
        self.logs
            .push((self.now, format!("DMA bus error at {address:08x}")));
    }
    pub fn dma_commit(&mut self, op: DmaOperation, result: Result<u32, ()>, now: u64) {
        if self.dma_plan() != Some(op) {
            return;
        }
        self.now = now;
        if self.busy.as_ref().is_some_and(|b| b.ready) {
            let b = self.busy.take().unwrap();
            if self.qos.is_some() && result.is_err() {
                self.qos_fail(4096);
                return;
            }
            if result.is_err() {
                self.logs
                    .push((now, "legacy TX status writeback ignored bus failure".into()));
            }
            if b.interrupt {
                self.flag(1);
            }
            if self.path_passes(false, false) {
                self.mmc_count(0x168, 0x108, 1 << 21);
                if self.mode == PhyMode::Pins && self.path.phy.is_some_and(|p| p.loopback) {
                    self.receive(RxLine {
                        end: b.end.unwrap_or(now.into()),
                        bytes: b.bytes,
                        fault: EthernetFault::None,

                        looped: true,
                    });
                } else {
                    self.packets.push(EthernetPacket {
                        // Notes are emitted after the actual output is recorded.
                        position: b.end.map_or(now, |e| e.pos),
                        bytes: b.bytes,
                    });
                    self.port_notes();
                }
            } else {
                self.logs
                    .push((now, "tx lost: RMII path unavailable".into()));
                self.note(EthWarning::RmiiPath);
            }
            return;
        }
        if self.qos.is_some() {
            return self.qos_commit(op, result);
        }
        if let Some(tx) = &mut self.tx {
            tx.commit(result);
            let outcome = tx.outcome().cloned();
            if let Some(outcome) = outcome {
                self.tx = None;
                match outcome {
                    TxOutcome::Frame(mut f) => {
                        self.regs.insert(CHTDR, f.next);
                        self.regs.insert(CHTBAR, f.buffer);
                        let cic = if self.reg(OMR) & (1 << 21) != 0 {
                            (f.first_control >> 22) & 3
                        } else {
                            0
                        };
                        let mut status = eth_frame::tx_insert(&mut f.bytes, cic);
                        if status != 0 {
                            status |= 1 << 15;
                        }
                        if f.first_control & (1 << 26) == 0 && f.bytes.len() < 60 {
                            f.bytes.resize(60, 0);
                        }
                        self.busy = Some(TxBusy {
                            descriptor: f.descriptor,
                            status: (f.last_control & !(1 << 31) & 0xfff00000) | status,
                            interrupt: f.last_control & (1 << 30) != 0,
                            bytes: f.bytes,
                            end: None,
                            ready: false,
                        });
                        self.schedule_tx();
                    }
                    TxOutcome::Suspended { descriptor } => {
                        self.regs.insert(CHTDR, descriptor);
                        self.tx_suspended = true;
                        self.flag(4);
                    }
                    TxOutcome::BusError { address } => self.bus_error(address),
                    TxOutcome::DescriptorLimit { next } => {
                        self.regs.insert(CHTDR, next);
                        self.logs
                            .push((now, "descriptor scan yielded after 1024 entries".into()));
                    }
                }
            }
            return;
        }
        if let Some(rx) = &mut self.rx {
            rx.commit(result);
            if rx.preflight_complete && !self.rx_dequeued {
                self.fifo_bytes -= self.rx_fifo.pop_front().unwrap().0.len();
                self.rx_dequeued = true;
                self.rx_suspended = false;
                self.rx_refetch = false;
            }
            let outcome = rx.outcome().cloned();
            if let Some(outcome) = outcome {
                self.rx = None;
                match outcome {
                    RxOutcome::Complete {
                        next,
                        buffer,
                        interrupt,
                    } => {
                        self.regs.insert(CHRDR, next);
                        self.regs.insert(CHRBAR, buffer);
                        if interrupt {
                            self.flag(64);
                        }
                    }
                    RxOutcome::Suspended { .. } => {
                        let discard =
                            self.rx_refetch && self.rx_suspended && self.reg(OMR) & (1 << 24) == 0;
                        self.rx_suspended = true;
                        self.rx_refetch = false;
                        self.flag(128);
                        if discard {
                            self.mfc = self.mfc.saturating_add(self.rx_fifo.len() as u32);
                            self.rx_fifo.clear();
                            self.fifo_bytes = 0;
                        }
                    }
                    RxOutcome::BusError { address } => self.bus_error(address),
                }
            }
            return;
        }
        if self.tx_running() {
            self.tx = Some(TxDma::new(self.reg(CHTDR), self.reg(TDLAR)).with_layout(self.reg(BMR)));
        } else if self.rx_ready() {
            let (data, status) = self.rx_fifo.front().unwrap().clone();
            self.rx_dequeued = false;
            self.rx = Some(
                RxDma::new(self.reg(CHRDR), self.reg(RDLAR), data, status)
                    .expect("nonempty frame")
                    .with_layout(self.reg(BMR), self.reg(0) & (1 << 10) != 0),
            );
        }
    }
    fn status(&self) -> u32 {
        let mut v = self.reg(SR) & !(NIS | AIS | (0x3f << 17));
        if v & NORMAL & self.reg(IER) != 0 {
            v |= NIS;
        }
        if v & ABNORMAL & self.reg(IER) != 0 {
            v |= AIS;
        }
        let tx = if self.busy.is_some() {
            2
        } else if self.reg(OMR) & (1 << 13) == 0 {
            0
        } else if self.tx_suspended {
            6
        } else {
            1
        };
        let rx = if self.reg(OMR) & 2 == 0 {
            0
        } else if self.rx_suspended {
            4
        } else {
            3
        };
        v | (tx << 20) | (rx << 17)
    }
    fn missed(&self) -> u32 {
        self.mfc.min(65535)
            | if self.mfc > 65535 { 1 << 16 } else { 0 }
            | (self.mfa.min(2047) << 17)
            | if self.mfa > 2047 { 1 << 28 } else { 0 }
    }
    fn value(&self, o: u32) -> u32 {
        match o {
            SR => self.status(),
            BMR => self.reg(BMR) | u32::from(self.sr_pending),
            MFBOCR => self.missed(),
            TPDR | RPDR => 0,
            _ => self.reg(o),
        }
    }
}
impl IrqSource for Eth {
    fn irq_level(&self) -> bool {
        if let Some(q) = &self.qos {
            return q.irq();
        }
        let s = self.status();
        let i = self.reg(IER);
        s & NIS != 0 && i & NIS != 0
            || s & AIS != 0 && i & AIS != 0
            || !self.legacy_mmc
                && ((self.reg(0x104) & !self.reg(0x10c)) | (self.reg(0x108) & !self.reg(0x110)))
                    != 0
    }
}
impl Timed for Eth {
    fn next_deadline(&self) -> Option<u64> {
        self.rx_line
            .front()
            .map(|r| r.end.pos)
            .into_iter()
            .chain(
                self.busy
                    .as_ref()
                    .filter(|b| !b.ready && self.clock)
                    .and_then(|b| b.end)
                    .map(|p| p.pos.max(self.now)),
            )
            .chain(self.qos.as_ref().and_then(|q| q.reset_due))
            .chain(self.smi.as_ref().filter(|_| self.clock).and_then(|s| s.due))
            .min()
    }
    fn on_deadline(&mut self) -> Effects {
        if let Some(t) = self.next_deadline() {
            self.now = t;
            if let Some(q) = &mut self.qos {
                if q.reset_due == Some(t) {
                    q.reset_due = None;
                    self.sr_pending = false;
                    return Effects::default();
                }
            }
            // RX line deadlines survive MAC gating; their timestamps can
            // coincide with a paused SMI or TX event.
            if self.clock && self.smi.as_ref().is_some_and(|s| s.due == Some(t)) {
                if self.mdio_input.is_none() && self.smi.as_ref().is_some_and(|s| s.sampling()) {
                    self.note(EthWarning::UnknownMdio);
                }
                let s = self.smi.as_mut().unwrap();
                if let Some(data) = s.step(t, self.mdio_input) {
                    if let Some(data) = data {
                        self.regs.insert(0x14, u32::from(data));
                    }
                    self.regs.insert(0x10, self.reg(0x10) & !1);
                    self.smi = None;
                } else {
                    self.time_exhausted |= s.due.is_none();
                }
                return Effects::default();
            }
            if self.clock
                && self
                    .busy
                    .as_ref()
                    .is_some_and(|b| !b.ready && b.end.is_some_and(|e| e.pos <= t))
            {
                self.busy.as_mut().unwrap().ready = true;
            } else if let Some(f) = self.rx_line.pop_front_if(|r| r.end.pos == t) {
                self.receive(f);
            }
        }
        Effects::default()
    }
}
impl Resettable for Eth {
    fn reset(&mut self, now: u64) {
        self.now = now;
        self.soft_reset();
        self.sr_pending = false;
    }
}
impl MmioDevice for Eth {
    fn dma_effect_phase(&self) -> DmaEffectPhase {
        DmaEffectPhase::CpuRetirement
    }
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        super::access::check(o, a, 0x1400)?;
        let val = if self.qos.is_some() {
            self.qos_value(o & !3)
        } else {
            self.value(o & !3)
        };
        Ok(super::access::extract(val, o, a.width))
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        let v = self.peek(o, a)?;
        if self.qos.is_some() {
            return Ok(v);
        }
        self.now = a.position;
        if !self.legacy_mmc {
            let counter = o & !3;
            if let Some((_, status, bit)) = MMC_COUNTERS.iter().find(|(reg, _, _)| *reg == counter)
            {
                if self.reg(*status) & bit != 0 {
                    self.regs.insert(*status, self.reg(*status) & !bit);
                }
                if self.reg(0x100) & 4 != 0 {
                    self.regs.remove(&counter);
                }
            }
        }
        if o & !3 == MFBOCR {
            self.mfc = 0;
            self.mfa = 0;
        }
        Ok(v)
    }
    fn write(&mut self, o: u32, v: u32, a: Access) -> Result<Effects, AccessError> {
        super::access::check(o, a, 0x1400)?;
        self.now = a.position;
        if !self.clock {
            return Ok(Effects::default());
        }
        let v = super::access::payload(v, o, a.width);
        if self.qos.is_some() {
            self.qos_write(o & !3, v, super::access::payload(u32::MAX, o, a.width));
            return Ok(Effects::default());
        }
        let o = o & !3;
        match o {
            BMR if v & 1 != 0 => {
                self.soft_reset();
                self.sr_pending = !self.clock_present(false) || !self.clock_present(true);
                if self.sr_pending {
                    self.note(EthWarning::RmiiPath);
                }
            }
            SR => {
                self.regs
                    .insert(SR, self.reg(SR) & !(v & (NORMAL | ABNORMAL | AIS | NIS)));
            }
            OMR => {
                let old = self.reg(OMR);
                if v & (1 << 13) != 0 && old & (1 << 13) == 0 {
                    self.regs.insert(CHTDR, self.reg(TDLAR));
                    self.tx_suspended = false;
                }
                if v & (1 << 13) == 0 && old & (1 << 13) != 0 {
                    self.flag(2);
                }
                if v & 2 != 0 && old & 2 == 0 {
                    self.regs.insert(CHRDR, self.reg(RDLAR));
                    self.rx_suspended = false;
                }
                if v & 2 == 0 && old & 2 != 0 {
                    self.flag(256);
                }
                self.regs.insert(o, v & !(1 << 20));
            }
            TPDR => self.tx_suspended = false,
            RPDR => self.rx_suspended = false,
            TDLAR => {
                self.regs.insert(o, v & !3);
                self.regs.insert(CHTDR, v & !3);
                self.tx = None;
            }
            RDLAR => {
                self.regs.insert(o, v & !3);
                self.regs.insert(CHRDR, v & !3);
                self.rx = None;
            }
            0x100 if !self.legacy_mmc => {
                self.regs.insert(o, v & 0x2e);
                if v & 0x11 != 0 {
                    for (counter, _, _) in MMC_COUNTERS {
                        let preset = if v & 1 != 0 {
                            0
                        } else if v & 32 != 0 {
                            0xfffffff0
                        } else {
                            0x7ffffff0
                        };
                        self.regs.insert(counter, preset);
                    }
                    self.regs.remove(&0x104);
                    self.regs.remove(&0x108);
                }
            }
            0x104 | 0x108 | 0x14c | 0x150 | 0x168 | 0x194 | 0x198 | 0x1c4 if !self.legacy_mmc => {}
            0x10c => {
                self.regs.insert(o, v & 0x20060);
            }
            0x110 => {
                self.regs.insert(o, v & 0x20c000);
            }
            CHTDR | CHRDR | CHTBAR | CHRBAR | MFBOCR => {}
            0x10 | 0x14 if self.smi.is_some() => {
                self.logs
                    .push((self.now, "MDIO register write ignored while busy".into()));
            }
            0x10 if self.mode == PhyMode::Pins && v & 1 != 0 => {
                let s = Smi::new(v, self.reg(0x14) as u16, self.now);
                self.time_exhausted |= s.due.is_none();
                self.smi = Some(s);
                self.regs.insert(o, v);
            }
            0x10 => {
                if v & 1 != 0 {
                    let mut data = 65535;
                    let target = (v >> 11) & 31;
                    let reg = (v >> 6) & 31;
                    if let (PhyMode::Internal { address, .. }, Some(phy)) =
                        (self.mode, &mut self.phy)
                    {
                        if target == u32::from(address) {
                            if v & 2 != 0 {
                                phy.write(reg, *self.regs.get(&0x14).unwrap_or(&0) as u16);
                            } else {
                                data = u32::from(phy.read(reg));
                            }
                        }
                    }
                    if v & 2 == 0 {
                        self.regs.insert(0x14, data);
                    }
                    self.regs.insert(o, v & !1);
                } else {
                    self.regs.insert(o, v);
                }
            }
            0x14 => {
                self.regs.insert(o, v & 65535);
            }
            _ => {
                self.regs.insert(o, v);
            }
        }
        self.update();
        Ok(Effects::default())
    }
    fn access_limitation(&self, o: u32, v: Option<u32>, a: Access) -> Option<AccessLimitation> {
        let o = o & !3;
        if v.is_some() && !self.clock {
            return Some(AccessLimitation::ClockDisabledWrite);
        }
        if self.qos.is_some() {
            return (!Qos::known(o)).then_some(AccessLimitation::RegisterStoredOnly);
        }
        if let Some(v) = v {
            let bits = match o {
                4 => v & 0xc0,
                0x700 => v & 1,
                _ => 0,
            };
            if bits != 0 {
                return Some(AccessLimitation::BitsNotModeled { bits });
            }
        }
        let _ = a;
        (!matches!(
            o,
            0..=0x5c
                | 0x100
                | 0x104
                | 0x108
                | 0x10c
                | 0x110
                | 0x14c
                | 0x150
                | 0x168
                | 0x194
                | 0x198
                | 0x1c4
                | BMR
                | TPDR
                | RPDR
                | RDLAR
                | TDLAR
                | SR
                | OMR
                | IER
                | MFBOCR
                | CHTDR
                | CHRDR
                | CHTBAR
                | CHRBAR
        ))
        .then_some(AccessLimitation::RegisterStoredOnly)
    }
}

#[test]
fn mmc_mask_does_not_stop_counting_or_hide_status() {
    let mut eth = Eth::new(PhyMode::None);
    let access = Access {
        width: Width::Word,
        position: 0,
    };
    eth.write(0x110, u32::MAX, access).unwrap();
    assert_eq!(eth.peek(0x110, access), Ok(0x20c000));
    eth.write(0x100, 16, access).unwrap(); // halfway minus 16
    for _ in 0..16 {
        eth.mmc_count(0x168, 0x108, 1 << 21);
    }
    assert_eq!(eth.peek(0x108, access), Ok(1 << 21));
    assert!(!eth.irq_level());
    eth.write(0x110, 0, access).unwrap();
    assert!(eth.irq_level());
    eth.write(0x100, 4, access).unwrap();
    assert_eq!(eth.read(0x168, access), Ok(0x80000000));
    assert_eq!(eth.peek(0x168, access), Ok(0));
    assert!(!eth.irq_level());
}

#[test]
fn wire_deadlines_do_not_gain_edges_on_repeated_pll_changes() {
    // At 16 MHz, three remaining edges are 187.5 ns. A transition to
    // 180 MHz makes this 33.75 cycles. Preserve the 0.25-cycle remainder.
    let mut due = WireEdge::from(103);
    for _ in 0..20 {
        due.rebase(100, 16_000_000, 180_000_000).unwrap();
        assert_eq!((due.pos, due.early), (134, Some((1, 4))));
        due.rebase(100, 180_000_000, 16_000_000).unwrap();
        assert_eq!((due.pos, due.early), (103, None));
    }
}
