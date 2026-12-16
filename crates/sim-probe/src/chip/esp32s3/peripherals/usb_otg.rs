//! ESP32-S3 DWC2 full-speed core. All delays are remaining 480 MHz quanta.
mod device;
mod dma;
mod endpoints;
mod host;
mod registers;
mod timing;
use crate::adapters::json::{obj, JsonValue as V};
use device::{Peer, EPS};
use endpoints::Endpoint;
pub use endpoints::{Handshake, HostToken};
use host::Channel;
use std::collections::VecDeque;
pub(in crate::chip::esp32s3) const BASE: u64 = 0x6008_0000;
pub(in crate::chip::esp32s3) const WRAP: u64 = 0x6003_9000;
pub(in crate::chip::esp32s3) fn handles(a: u64) -> bool {
    a >> 16 == BASE >> 16 || a >> 12 == WRAP >> 12
}
const W1C: u32 = 0xf0f2fc0a;
const ENABLE: u32 = 1 << 31;
const FRAME: u64 = 480000;
#[derive(Clone, Debug, PartialEq)]
pub enum UsbOtgDeviceAction {
    Attach,
    Detach,
    InterruptIn(Vec<u8>),
    Stall(u8),
}
#[derive(Clone, PartialEq)]
pub(in crate::chip::esp32s3) struct UsbOtg {
    wrap: u32,
    test: u32,
    date: u32,
    gotg: u32,
    otgint: u32,
    ahb: u32,
    usb: u32,
    reset: u32,
    raw: u32,
    mask: u32,
    rx_size: u32,
    tx_size: [u32; 6],
    dfifo: u32,
    hcfg: u32,
    hfir: u32,
    frame: u16,
    ha_mask: u32,
    flb: u32,
    port: u32,
    pcgc: u32,
    dcfg: u32,
    dctl: u32,
    dsts: u32,
    ep_masks: [u32; 2],
    da_mask: u32,
    emp_mask: u32,
    daux: [u32; 3],
    ch: [Channel; 8],
    ep: [[Endpoint; 7]; 2],
    rx: VecDeque<u32>,
    status: VecDeque<u32>,
    tx: [VecDeque<u32>; 8],
    peer: Peer,
    signals: u8,
    owner: bool,
    pll: bool,
    host: bool,
    session_started: bool,
    role_due: Option<u64>,
    rst_due: Option<u64>,
    line_due: Option<u64>,
    enable_due: Option<u64>,
    sof: Option<u64>,
    reset_age: u64,
    resume_age: u64,
    sof_guard: Option<u64>,
    turn: u8,
    worker: Option<u8>,
    work_due: Option<u64>,
    generation: u64,
    priority: bool,
    fault: Option<(u32, bool, host::Phase)>,
    dev: endpoints::DeviceBus,
}
impl Default for UsbOtg {
    fn default() -> Self {
        Self {
            wrap: 0x1c0000,
            test: 0,
            date: 0x02102010,
            gotg: 0,
            otgint: 0,
            ahb: 0,
            usb: 0x1440,
            reset: 0,
            raw: 0,
            mask: 0,
            rx_size: 256,
            tx_size: [
                0x01000100, 0x10000200, 0x10000200, 0x10000200, 0x10000200, 0x10000200,
            ],
            dfifo: 256,
            hcfg: 0,
            hfir: 48000,
            frame: 0x3fff,
            ha_mask: 0,
            flb: 0,
            port: 0,
            pcgc: 0,
            dcfg: 0,
            dctl: 0,
            dsts: 0,
            ep_masks: [0; 2],
            da_mask: 0,
            emp_mask: 0,
            daux: [0; 3],
            ch: Default::default(),
            ep: Default::default(),
            rx: Default::default(),
            status: Default::default(),
            tx: Default::default(),
            peer: Default::default(),
            signals: 0,
            owner: false,
            pll: false,
            host: false,
            session_started: false,
            role_due: None,
            rst_due: None,
            line_due: None,
            enable_due: None,
            sof: None,
            reset_age: 0,
            resume_age: 0,
            sof_guard: None,
            turn: 0,
            worker: None,
            work_due: None,
            generation: 0,
            priority: false,
            fault: None,
            dev: Default::default(),
        }
    }
}
impl UsbOtg {
    pub fn module_reset(&mut self) {
        let mut peer = std::mem::take(&mut self.peer);
        peer.clear();
        *self = Self {
            peer,
            generation: self.generation + 1,
            ..Default::default()
        }
    }
    fn core_reset(&mut self) {
        let (wrap, test, date, env) = (
            self.wrap,
            self.test,
            self.date,
            (self.owner, self.pll, self.signals),
        );
        let host = self.host;
        self.module_reset();
        (self.wrap, self.test, self.date) = (wrap, test, date);
        (self.owner, self.pll, self.signals) = env;
        self.host = host;
    }
    pub fn action(&mut self, a: UsbOtgDeviceAction, on: bool) -> Result<(), String> {
        use UsbOtgDeviceAction::*;
        let ready = on && self.host && self.connected() && self.peer.config != 0;
        match a {
            Attach if !self.peer.present && self.peer.epoch < (1 << 53) - 1 => {
                self.peer.present = true;
                self.peer.epoch += 1;
                self.peer.clear()
            }
            Detach if self.peer.present => {
                self.peer.present = false;
                self.peer.detaches += 1;
                self.peer.clear();
                self.invalidate()
            }
            InterruptIn(b)
                if ready && (1..=16).contains(&b.len()) && self.peer.reports.len() < 16 =>
            {
                self.peer.reports.push_back(b)
            }
            Stall(e) if ready => {
                let i = EPS
                    .iter()
                    .position(|v| *v == e)
                    .ok_or("unsupported USB OTG endpoint")?;
                if self.peer.halted[i] {
                    return Err("USB OTG endpoint already halted".into());
                }
                self.peer.halted[i] = true
            }
            _ => return Err("invalid USB OTG action for current state".into()),
        }
        self.lines();
        Ok(())
    }
    pub fn state(&self, on: bool) -> V {
        let n = |x: u64| V::Uint(x);
        let b = V::Bool;
        let opt = |x: u8| {
            if self.peer.present {
                n(x.into())
            } else {
                V::Null
            }
        };
        obj([
            (
                "role",
                V::String(if self.host { "host" } else { "device" }.into()),
            ),
            (
                "owner",
                V::String(if self.owner { "otg" } else { "usb_serial_jtag" }.into()),
            ),
            (
                "last_fault",
                self.fault.map_or(V::Null, |(a, w, p)| {
                    obj([
                        ("address", n(a.into())),
                        ("write", b(w)),
                        ("phase", V::String(format!("{p:?}").to_ascii_lowercase())),
                    ])
                }),
            ),
            ("endpoint_counts", self.peer.counts()),
            ("present", b(self.peer.present)),
            ("epoch", n(self.peer.epoch)),
            ("link", b(on && self.connected())),
            ("powered", b(self.port & 4096 != 0)),
            ("enabled", b(self.port & 4 != 0)),
            ("reset", b(self.port & 256 != 0)),
            ("suspended", b(self.port & 128 != 0)),
            ("frame", n(self.frame.into())),
            ("address", opt(self.peer.address)),
            ("configuration", opt(self.peer.config)),
            ("halted", V::Array(self.peer.halted.map(b).to_vec())),
            ("bulk_depth", n(self.peer.bulk.len() as u64)),
            ("report_depth", n(self.peer.reports.len() as u64)),
            (
                "channels",
                V::Array(self.ch.iter().map(Channel::observation).collect()),
            ),
            ("ep0_stage", V::String(self.peer.stage().into())),
            (
                "active_channels",
                n(self
                    .ch
                    .iter()
                    .enumerate()
                    .fold(0, |m, (i, c)| m | u64::from(c.ctl & ENABLE != 0) << i)),
            ),
            (
                "counters",
                obj([
                    ("packets", n(self.peer.packets)),
                    ("bytes", n(self.peer.bytes)),
                    ("setups", n(self.peer.setups)),
                    ("completed", n(self.peer.completed)),
                    ("naks", n(self.peer.naks)),
                    ("stalls", n(self.peer.stalls)),
                    ("resets", n(self.peer.resets)),
                    ("attaches", n(self.peer.epoch)),
                    ("detaches", n(self.peer.detaches)),
                ]),
            ),
            ("transcript_sha256", V::String(self.peer.digest.hex())),
        ])
    }
    pub fn valid(&self) -> bool {
        self.peer.valid()
            && self.wrap & !0x807fffff == 0
            && self.gotg & !0xc0cfe == 0
            && self.otgint & !0xe0304 == 0
            && self.ahb & !0x1bf == 0
            && self.usb & !0x60003f47 == 0
            && self.usb >> 29 & 3 != 3
            && self.reset & !0x7f5 == 0
            && self.mask & !0xf7fefcfe == 0
            && self.rx_size <= 65535
            && self.hcfg & !0x07800007 == 0
            && self.hfir <= 0x1ffff
            && self.port & !0x1f1ef == 0
            && self.pcgc & !0x10f == 0
            && self.dcfg & !0x01801ff7 == 0
            && self.da_mask & !0x007f007f == 0
            && self.emp_mask <= 127
            && self.role_due.is_some()
                == (self.host != self.desired_host() && (self.session_started || self.owner))
            && self.rst_due.is_some() == (self.reset & 0x35 != 0)
            && self
                .line_due
                .is_none_or(|q| q <= 10 && self.port & 1 == 0 && self.cable())
            && self
                .enable_due
                .is_none_or(|q| q <= 10 && self.port & 256 == 0 && self.cable())
            && self.sof.is_some() == (self.port & 0x1185 == 0x1005 && self.cable())
            && self.resume_age <= 9600000
            && self
                .sof_guard
                .is_none_or(|q| self.sof.is_some() && q > 0 && q <= 1400)
            && self.test < 16
            && self.frame < 0x4000
            && self.raw & !W1C == 0
            && self.ha_mask < 256
            && self.turn < 8
            && self
                .worker
                .is_none_or(|i| i < 8 && self.ch[i as usize].active())
            && (!self.host || !self.dev.busy())
            && self.work_due.is_some() == self.worker.is_some()
            && self.reset_age <= 4800000
            && (self.port & 4 == 0 || self.port & 0x1101 == 0x1001)
            && self.rx.len() <= 256
            && self.status.len() <= 256
            && self.tx.iter().all(|q| q.len() <= 256)
            && self.ch.iter().all(Channel::valid)
            && self.ep.iter().flatten().all(Endpoint::valid)
            && self.dev.valid()
            && [
                self.work_due,
                self.sof,
                self.enable_due,
                self.line_due,
                self.rst_due,
                self.role_due,
            ]
            .into_iter()
            .flatten()
            .all(|d| d > 0 && d <= 12000000)
    }
}
#[cfg(test)]
impl UsbOtg {
    pub fn corrupt(&mut self, i: usize) {
        match i {
            2 => self.frame = 0x4000,
            3 => self.wrap |= 1 << 30,
            4 => self.work_due = Some(0),
            5 => self.peer.config = 4,
            6 => self.turn = 8,
            7 => self.peer.epoch += 1,
            8 => self.mask = 1,
            9 => self.reset = 1,
            10 => self.role_due = Some(1),
            11 => self.sof_guard = Some(1401),
            12 => self.sof = Some(1),
            13 => self.peer.corrupt_tail(),
            14 => self.peer.reports.push_back(vec![]),
            15 => self.tx[0].resize(257, 0),
            16 => self.ch[0].corrupt(0),
            17 => self.ch[1].corrupt(1),
            18 => self.ch[2].corrupt(2),
            20 => self.ch[3].corrupt(3),
            21 => self.ch[3].corrupt(4),
            _ => self.owner = !self.owner,
        }
    }
}
