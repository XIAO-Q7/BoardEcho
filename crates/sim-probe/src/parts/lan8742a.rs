//! Adapted from project-owned legacy parts/lan8742a.rs at
//! 4981cbc20f16e58e5753b6049dd592da37f1f3dc. Typed local effects replace old Part/Bus.
//! Microchip LAN8742A 10/100 Ethernet PHY (datasheet DS00001989A): the MDC / MDIO pins of the
//! station management interface (SMI), the management registers, and the RMII side as a line
//! state (`Part::phy_line`). Pins: MDC (in), MDIO (bidirectional, open drain towards the net
//! pull-up: the PHY only drives it during the data bits of a read), and the seven RMII signals
//! REF_CLK (= nINT/REFCLKO in REF_CLK Out mode, the NUCLEO-144 configuration: UM1974 6.11), CRS_DV,
//! RXD0, RXD1 (out) and TX_EN, TXD0, TXD1 (in). The RMII pins carry no levels in the simulation:
//! frames pass at frame level through the MAC model, which checks per frame that these pins are
//! wired to its own RMII pins (spike/f4/README.md, L1b).
//!
//! RMII line state (`phy_line`, chapter 3.8 / register 0): general power-down (BMCR.11) stops
//! REFCLKO (3.8.3.1 note) and the data path; isolate (BMCR.10) ignores TXD / TXEN and leaves the
//! RMII (3.8.5; REFCLKO assumed to keep running -- not stated); near-end loopback (BMCR.14) returns
//! the MAC's frames on RXD and powers the transmitter down (3.8.10.1); no link: nothing from the
//! cable. Speed / duplex: with auto-negotiation enabled (BMCR.12) the result with the assumed link
//! partner (100BASE-TX full duplex, as register 31 reports), else BMCR.13 / BMCR.8.
//!
//! SMI (DS00001989A 3.5, Figures 3-5 / 3-6; IEEE 802.3 22.2.4.5; RM0090 33.4.1 Table 186):
//! MDIO is latched on the rising edge of MDC. Frame: preamble of 1s (32 bits; the decoder accepts
//! any run of at least 32 ones -- the PHY does not need more, "preamble suppression" is not
//! supported by the LAN8742A and frames with fewer than 32 ones are ignored), start 01, opcode 10 =
//! read / 01 = write, PHY address (5 bits MSB first), register (5 bits), turnaround, 16 data bits
//! MSB first. Read: the PHY releases MDIO in the first turnaround bit, drives 0 in the second and
//! then the data bits; each bit is changed after the rising edge of MDC that latched the previous
//! one (tval max 300 ns after the rising edge, 5.6.5) -- modelled as: the new bit appears at that
//! rising edge, so the MAC samples it at the next one. Write: the PHY ignores the turnaround bits
//! and latches the 16 data bits. A frame for another PHY address is ignored (MDIO not driven). The
//! PHY address comes from the strap PHYAD0 (3.7.1): `params.phy_addr` (NUCLEO-144: RXER/PHYAD0
//! pulled down by R41 10k -> 0, UM1974 Rev 7 schematic).
//!
//! Registers (chapter 4): BMCR (0) soft reset self-clearing at once, restart auto-negotiation
//! self-clearing at once; BMSR (1) abilities 0x7809 + link (bit 2) + auto-negotiation complete
//! (bit 5) when `link` and auto-negotiation is enabled; ID1 (2) 0x0007, ID2 (3) 0xC131 (the
//! revision nibble "may vary dependent on the silicon revision": 1 -- not read from a board); ANAR
//! (4) 0x01E1; ANLPAR (5) 0x45E1 with link (an assumed partner: 100/10 full / half, symmetric
//! pause, acknowledge); 29 interrupt sources (auto-negotiation complete / link down latched, read
//! clears); 30 mask; 31 special status: auto-negotiation done (bit 12) and the speed indication
//! (bits 4:2, 4.2.18: 001 10H, 101 10F, 010 100H, 110 100F) of the mode the link runs at:
//! negotiated = the best mode in both ANAR and the partner's 0x45E1 (100 full > 100 half > 10 full
//! then 10 half; none in common: no link), or forced by BMCR.13 / BMCR.8 with auto-negotiation off
//! (the partner is assumed to follow). Every other register reads 0 and stores writes. Link
//! negotiation is immediate (spike/f4/HW-CHECKLIST-F4.md C7). Same register behaviour as the
//! former built-in PHY of the ETH model (`ip/eth_f4.rs` up to 8233e3b), except the speed
//! indication now follows ANAR / forced mode.
//!
//! Detector `phy_mdc_timing`: an MDC half period shorter than 160 ns or a period shorter than
//! 400 ns (tclkh / tclkl / tclkp, 5.6.5 Table 5-15), first time only.
use std::collections::BTreeMap;

use super::{PartContext as PartCtx, PartDiagnosticKind, PartValue as Value, PinDef, PinDirection};
use crate::fabric::{
    digital::Drive,
    frame::{LinkMode, LinkSpeed, PhyLine},
};

pub(super) const PINS: &[PinDef] = &[
    PinDef {
        name: std::borrow::Cow::Borrowed("MDC"),
        direction: PinDirection::Input,
    },
    PinDef {
        name: std::borrow::Cow::Borrowed("MDIO"),
        direction: PinDirection::Bidirectional,
    },
    // RMII (parts::RMII names): REF_CLK = nINT/REFCLKO in REF_CLK Out mode
    PinDef {
        name: std::borrow::Cow::Borrowed("REF_CLK"),
        direction: PinDirection::Output,
    },
    PinDef {
        name: std::borrow::Cow::Borrowed("CRS_DV"),
        direction: PinDirection::Output,
    },
    PinDef {
        name: std::borrow::Cow::Borrowed("RXD0"),
        direction: PinDirection::Output,
    },
    PinDef {
        name: std::borrow::Cow::Borrowed("RXD1"),
        direction: PinDirection::Output,
    },
    PinDef {
        name: std::borrow::Cow::Borrowed("TX_EN"),
        direction: PinDirection::Input,
    },
    PinDef {
        name: std::borrow::Cow::Borrowed("TXD0"),
        direction: PinDirection::Input,
    },
    PinDef {
        name: std::borrow::Cow::Borrowed("TXD1"),
        direction: PinDirection::Input,
    },
];
const P_MDC: usize = 0;
const P_MDIO: usize = 1;
/// CRS_DV, RXD0, RXD1: driven low between frames (frames themselves pass at frame level)
const P_RX_OUT: std::ops::RangeInclusive<usize> = 3..=5;

/// Management registers (behaviour above).
#[derive(Clone, Debug, PartialEq)]
pub struct Regs {
    pub link: bool,
    regs: [u16; 32],
    /// register 29 latched sources (read clears)
    isf: u16,
}

impl Regs {
    pub fn new(link: bool) -> Regs {
        let mut r = Regs {
            link,
            regs: [0; 32],
            isf: 0,
        };
        r.reset();
        r
    }
    /// Values after a soft reset with MODE[2:0] = 111 ("all capable, auto-negotiation enabled",
    /// the NUCLEO strapping -- inferred from the board schematic defaults, not read).
    fn reset(&mut self) {
        self.regs = [0; 32];
        self.regs[0] = 0x1000; // auto-negotiation enable
        self.regs[2] = 0x0007;
        self.regs[3] = 0xc131;
        self.regs[4] = 0x01e1;
        self.regs[31] = 0x0040; // reserved field "write as 0000010b"
        if self.link {
            self.isf |= (1 << 6) | (1 << 3); // auto-negotiation complete, LP acknowledge
        }
    }
    fn an_done(&self) -> bool {
        self.link && self.regs[0] & 0x1000 != 0 && self.mode().is_some()
    }
    /// BMCR.11 general power-down
    pub fn power_down(&self) -> bool {
        self.regs[0] & 0x0800 != 0
    }
    /// Line mode with the link up: (Mbit/s, full duplex); None = no link (no cable link, power
    /// down, or nothing in common with the partner).
    pub fn mode(&self) -> Option<(u32, bool)> {
        if !self.link || self.power_down() {
            return None;
        }
        let b = self.regs[0];
        if b & 0x1000 == 0 {
            return Some((if b & 0x2000 != 0 { 100 } else { 10 }, b & 0x0100 != 0));
        }
        // ANAR technology bits 8..5 (100FD, 100HD, 10FD, 10HD) shared with the partner (0x45E1)
        let common = self.regs[4] & 0x45e1 & 0x01e0;
        [
            (0x100, (100, true)),
            (0x080, (100, false)),
            (0x040, (10, true)),
            (0x020, (10, false)),
        ]
        .iter()
        .find(|x| common & x.0 != 0)
        .map(|x| x.1)
    }
    pub fn read(&mut self, r: u32) -> u16 {
        match r {
            1 => {
                0x7809
                    | if self.link { 1 << 2 } else { 0 }
                    | if self.an_done() { 1 << 5 } else { 0 }
            }
            5 => {
                if self.an_done() {
                    0x45e1
                } else {
                    0
                }
            }
            29 => std::mem::take(&mut self.isf),
            31 => {
                let base = self.regs[31] & !0x101c;
                let speed = match self.mode() {
                    Some((10, false)) => 0b001,
                    Some((10, true)) => 0b101,
                    Some((_, false)) => 0b010,
                    Some(_) => 0b110,
                    None => 0,
                };
                base | if self.an_done() { 1 << 12 } else { 0 } | (speed << 2)
            }
            r => self.regs[r as usize & 31],
        }
    }
    pub fn write(&mut self, r: u32, v: u16) {
        match r {
            0 => {
                if v & 0x8000 != 0 {
                    self.reset();
                } else {
                    // restart auto-negotiation (bit 9) self-clears
                    self.regs[0] = v & !0x8200;
                    if v & 0x0200 != 0 && self.link {
                        self.isf |= 1 << 6;
                    }
                }
            }
            1 | 2 | 3 | 5 | 29 => {} // read only (ID registers R/W per the data sheet, kept constant)
            30 => self.regs[30] = v & 0x01fe,
            r => self.regs[r as usize & 31] = v,
        }
    }
}

/// SMI frame decoder state, advanced on each rising MDC edge.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Smi {
    /// counting preamble ones
    Preamble(u32),
    /// after >= 32 ones: waiting for the 0 of the start field
    Ready,
    /// collecting start (2nd bit), op, phy address, register: 13 bits after the start 0
    Header { bits: u32, n: u32 },
    /// read: `k` = index of the next bit the MAC latches: 0 TA1 (released), 1 TA2 (0), 2..17
    /// D15..D0 (driven by the PHY)
    ReadOut { k: u32, data: u16 },
    /// write: `k` = index of the next bit: 0, 1 turnaround (ignored), 2..17 D15..D0
    WriteIn { k: u32, reg: u32, data: u16 },
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Lan8742a {
    addr: u32,
    pub regs: Regs,
    smi: Smi,
    mdc: bool,
    mdio_in: bool,
    /// level driven on MDIO (None = released)
    out: Option<bool>,
    last_rise: Option<u64>,
    last_edge: Option<u64>,
    reported: bool,
    reads: u64,
    writes: u64,
}

impl Lan8742a {
    pub fn new(address: u8, link: bool) -> Result<Self, &'static str> {
        if address > 31 {
            return Err("PHY address must be 0..31");
        }
        Ok(Self {
            addr: u32::from(address),
            regs: Regs::new(link),
            smi: Smi::Preamble(0),
            mdc: false,
            mdio_in: true,
            out: None,
            last_rise: None,
            last_edge: None,
            reported: false,
            reads: 0,
            writes: 0,
        })
    }

    fn check_timing(&mut self, rising: bool, cx: &mut PartCtx) {
        let hz = cx.hz.max(1) as f64;
        let ns = |c: u64| c as f64 * 1e9 / hz;
        let mut bad = None;
        if let Some(t) = self.last_edge {
            if ns(cx.now.saturating_sub(t)) < 160.0 {
                bad = Some(format!(
                    "MDC {} time {:.0} ns < 160 ns (tclkh / tclkl)",
                    if rising { "low" } else { "high" },
                    ns(cx.now.saturating_sub(t))
                ));
            }
        }
        if rising {
            if let Some(t) = self.last_rise {
                if bad.is_none() && ns(cx.now.saturating_sub(t)) < 400.0 {
                    bad = Some(format!(
                        "MDC period {:.0} ns < 400 ns (tclkp)",
                        ns(cx.now.saturating_sub(t))
                    ));
                }
            }
            self.last_rise = Some(cx.now);
        }
        self.last_edge = Some(cx.now);
        if let (Some(b), false) = (bad, self.reported) {
            self.reported = true;
            cx.diag.push((
                PartDiagnosticKind::PhyMdcTiming,
                format!("{b} (LAN8742A DS00001989A 5.6.5 Table 5-15)"),
            ));
        }
    }

    /// One bit latched on a rising MDC edge.
    fn rise(&mut self, b: bool, cx: &mut PartCtx) {
        let prev = self.out;
        self.smi = match self.smi {
            Smi::Preamble(n) => {
                if b {
                    if n + 1 >= 32 {
                        Smi::Ready
                    } else {
                        Smi::Preamble(n + 1)
                    }
                } else {
                    Smi::Preamble(0)
                }
            }
            Smi::Ready => {
                if b {
                    Smi::Ready
                } else {
                    Smi::Header { bits: 0, n: 0 }
                }
            }
            Smi::Header { bits, n } => {
                let bits = (bits << 1) | b as u32;
                let n = n + 1;
                if n < 13 {
                    Smi::Header { bits, n }
                } else {
                    // bits: start2 (1), op (2), phy (5), reg (5)
                    let (st, op, pa, ra) =
                        (bits >> 12, (bits >> 10) & 3, (bits >> 5) & 31, bits & 31);
                    if st != 1 || pa != self.addr || !(op == 0b10 || op == 0b01) {
                        if st == 1 && pa == self.addr {
                            cx.log.push(format!("SMI opcode {op:02b} ignored"));
                        }
                        Smi::Preamble(0)
                    } else if op == 0b10 {
                        let data = self.regs.read(ra);
                        self.reads += 1;
                        cx.log.push(format!("SMI read reg {ra} = 0x{data:04x}"));
                        Smi::ReadOut { k: 0, data }
                    } else {
                        Smi::WriteIn {
                            k: 0,
                            reg: ra,
                            data: 0,
                        }
                    }
                }
            }
            // bit k has just been latched by the MAC; D0 (k = 17) ends the frame
            Smi::ReadOut { k, data } => {
                if k >= 17 {
                    Smi::Preamble(0)
                } else {
                    Smi::ReadOut { k: k + 1, data }
                }
            }
            Smi::WriteIn { k, reg, data } => {
                if k < 2 {
                    Smi::WriteIn {
                        k: k + 1,
                        reg,
                        data,
                    }
                } else {
                    let data = (data << 1) | b as u16;
                    if k == 17 {
                        self.regs.write(reg, data);
                        self.writes += 1;
                        // BMCR: isolate releases the RMII receive outputs
                        cx.drive_changed |= reg == 0;
                        cx.log.push(format!("SMI write reg {reg} <- 0x{data:04x}"));
                        Smi::Preamble(0)
                    } else {
                        Smi::WriteIn {
                            k: k + 1,
                            reg,
                            data,
                        }
                    }
                }
            }
        };
        // drive the bit the MAC latches at the next rising edge: TA1 released, TA2 = 0, D15..D0
        self.out = match self.smi {
            Smi::ReadOut { k: 1, .. } => Some(false),
            Smi::ReadOut { k, data } if (2..18).contains(&k) => Some(data >> (17 - k) & 1 != 0),
            _ => None,
        };
        if self.out != prev {
            cx.drive_changed = true;
        }
    }
}

impl Lan8742a {
    /// MDIO: open drain towards the pull-up (a 1 bit is the released line). CRS_DV / RXD0 /
    /// RXD1: low between frames, released when isolated (3.8.5). REF_CLK: a 50 MHz clock, not a
    /// level -- not driven here (its presence is `phy_line().ref_clk`).
    pub fn drive(&self, idx: usize) -> Drive {
        match idx {
            P_MDIO if self.out == Some(false) => Drive::Low,
            i if P_RX_OUT.contains(&i) && self.regs.regs[0] & 0x0400 == 0 => Drive::Low,
            _ => Drive::HighZ,
        }
    }
    pub fn phy_line(&self) -> PhyLine {
        let b = self.regs.regs[0];
        PhyLine {
            ref_clock: b & 0x0800 == 0,
            mode: self.regs.mode().map(|(speed, full_duplex)| LinkMode {
                speed: if speed == 10 {
                    LinkSpeed::Mbps10
                } else {
                    LinkSpeed::Mbps100
                },
                full_duplex,
            }),
            isolated: b & 0x0400 != 0,
            loopback: b & 0x4000 != 0,
        }
    }
    pub fn edge(&mut self, idx: usize, level: bool, cx: &mut PartCtx) {
        match idx {
            P_MDIO => self.mdio_in = level,
            P_MDC => {
                if level == self.mdc {
                    return;
                }
                self.mdc = level;
                self.check_timing(level, cx);
                if level {
                    let b = self.mdio_in;
                    self.rise(b, cx);
                }
            }
            _ => {}
        }
    }
    pub fn set_link(&mut self, up: bool, cx: &mut PartCtx) {
        if up != self.regs.link {
            self.regs.link = up;
            self.regs.isf |= if up { 1 << 6 } else { 1 << 4 };
            cx.log
                .push(format!("link {}", if up { "up" } else { "down" }));
        }
    }
    pub fn view(&self) -> BTreeMap<&'static str, Value> {
        BTreeMap::from([
            ("phy_addr", Value::Int(self.addr as u64)),
            ("link", Value::Bool(self.regs.link)),
            ("smi_reads", Value::Int(self.reads)),
            ("smi_writes", Value::Int(self.writes)),
            ("bmcr", Value::Int(self.regs.regs[0] as u64)),
            (
                "rmii",
                Value::Text(match (self.regs.power_down(), self.regs.mode()) {
                    (true, _) => "power-down".into(),
                    (_, None) => "no link".into(),
                    (_, Some((m, f))) => format!("{m}{}", if f { "FD" } else { "HD" }),
                }),
            ),
        ])
    }
}
