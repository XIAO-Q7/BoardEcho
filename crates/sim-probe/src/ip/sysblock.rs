//! Legacy functional system blocks and explicit register-only placeholders.
//! No real cache, debugger freeze timing, or RAM erase is implemented here.
use crate::component::*;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SysKind {
    Registers,
    Icache,
    Dcache,
    Ramcfg,
    DbgmcuU5,
    DbgmcuF4,
    DbgmcuH5,
    PwrH5,
    SyscfgU5,
    Vrefbuf,
}
impl SysKind {
    pub(crate) fn register_storage(self) -> bool {
        matches!(self, Self::Registers)
    }
}
#[derive(Clone, Debug)]
pub struct SysParams {
    pub kind: SysKind,
    pub size: u32,
    pub reset: BTreeMap<u32, u32>,
    pub idcode: u32,
    pub ccvr: u32,
    pub vref_pin: bool,
    pub trim: u32,
}
impl SysParams {
    pub fn new(kind: SysKind) -> Self {
        Self {
            kind,
            size: if matches!(kind, SysKind::Ramcfg | SysKind::DbgmcuU5) {
                0x1000
            } else {
                0x400
            },
            reset: BTreeMap::new(),
            idcode: 0,
            ccvr: 0xc7,
            vref_pin: true,
            trim: 0x20,
        }
    }
}
#[derive(Clone, Debug)]
pub struct SysBlock {
    params: SysParams,
    regs: BTreeMap<u32, u32>,
    clock_on: bool,
    hsi_on: bool,
    cc_ready: u32,
    transition: Option<u64>,
    supply_due: [Option<u64>; 2],
    log: Vec<(u64, String)>,
}
impl SysBlock {
    pub fn new(params: SysParams) -> Self {
        // The legacy ICACHE model owns its fixed reset image; it never consumed
        // the SVD reset map passed to the factory. Other system blocks do.
        let mut regs = if params.kind == SysKind::Icache {
            BTreeMap::new()
        } else {
            params.reset.clone()
        };
        match params.kind {
            SysKind::Icache => {
                regs.entry(0).or_insert(4);
            }
            SysKind::Dcache => {
                regs.insert(4, 2);
            }
            SysKind::PwrH5 => {
                regs.extend([(0, 12), (0x14, 8)]);
            }
            SysKind::DbgmcuU5 => {
                for (o, v) in [
                    (0xfc, 0x10001),
                    (0xfe8, 0x0a),
                    (0xff0, 0x0d),
                    (0xff4, 0xf0),
                    (0xff8, 5),
                    (0xffc, 0xb1),
                ] {
                    regs.entry(o).or_insert(v);
                }
            }
            SysKind::SyscfgU5 => {
                for (o, v) in [(8, 0x1f), (0x1c, 0x0a), (0x24, 0x7878)] {
                    regs.entry(o).or_insert(v);
                }
            }
            SysKind::Vrefbuf => {
                regs.entry(0).or_insert(2);
                regs.insert(4, params.trim);
            }
            _ => {}
        }
        Self {
            params,
            regs,
            clock_on: true,
            hsi_on: false,
            cc_ready: 0,
            transition: None,
            supply_due: [None; 2],
            log: Vec::new(),
        }
    }
    pub fn set_clock(&mut self, on: bool, hsi: bool) {
        self.clock_on = on;
        self.hsi_on = hsi;
        self.update_cc();
    }
    pub fn take_log(&mut self) -> Vec<(u64, String)> {
        std::mem::take(&mut self.log)
    }
    pub(crate) fn h5_power(&self) -> Option<(u32, bool)> {
        (self.params.kind == SysKind::PwrH5).then(|| (self.get(0), self.get(0x28) & 65536 != 0))
    }
    pub(crate) fn usb_supply(&self) -> bool {
        self.get(0x38) & (1 << 25) != 0
    }
    pub(crate) fn woke(&mut self, standby: bool) {
        if self.params.kind == SysKind::PwrH5 {
            self.regs
                .insert(4, self.get(4) | if standby { 64 } else { 32 });
        }
    }
    pub(crate) fn backup_write(&self) -> bool {
        self.params.kind == SysKind::PwrH5 && self.get(0x24) & 1 != 0
    }
    fn get(&self, o: u32) -> u32 {
        *self.regs.get(&o).unwrap_or(&0)
    }
    fn update_cc(&mut self) {
        if self.params.kind != SysKind::SyscfgU5 {
            return;
        }
        if !self.hsi_on {
            self.cc_ready = 0;
            return;
        }
        let en = self.get(0x1c);
        if en & 1 != 0 {
            self.cc_ready |= 256;
        }
        if en & 4 != 0 {
            self.cc_ready |= 512;
        }
    }
    fn reg(&self, o: u32) -> u32 {
        match (self.params.kind, o) {
            (SysKind::DbgmcuU5 | SysKind::DbgmcuF4 | SysKind::DbgmcuH5, 0) => self.params.idcode,
            (SysKind::SyscfgU5, 0x1c) => (self.get(o) & !0x300) | self.cc_ready,
            (SysKind::SyscfgU5, 0x20) => {
                if self.cc_ready & 256 != 0 {
                    self.params.ccvr
                } else {
                    0
                }
            }
            (SysKind::Dcache, 0x10..=0x24) => 0,
            (SysKind::Ramcfg, o) if o % 0x40 == 8 => self.get(o) & !256,
            (SysKind::Vrefbuf, 0) => {
                (self.get(o) & !8)
                    | if self.get(o) & 1 != 0 && self.params.vref_pin {
                        8
                    } else {
                        0
                    }
            }
            _ => self.get(o),
        }
    }
}
impl MmioDevice for SysBlock {
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        super::access::check(o, a, self.params.size)?;
        Ok(super::access::extract(self.reg(o & !3), o, a.width))
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        self.peek(o, a)
    }
    fn write(&mut self, o: u32, v: u32, a: Access) -> Result<Effects, AccessError> {
        super::access::check(o, a, self.params.size)?;
        if !self.clock_on {
            return Ok(Effects::default());
        }
        let lane = super::access::payload(u32::MAX, o, a.width);
        let v = super::access::payload(v, o, a.width);
        let o = o & !3;
        match (self.params.kind, o) {
            (SysKind::PwrH5, 0) => {
                if v & 128 != 0 {
                    self.regs.insert(4, 0);
                }
                self.regs
                    .insert(0, ((self.get(0) & !lane) | v) & 0x0781320d);
            }
            (SysKind::PwrH5, 0x20 | 0x38) => {
                let (i, en, flag, mask) = if o == 0x20 {
                    (0, 1, 65536, 0x303)
                } else {
                    (1, 1 << 24, 1 << 24, 3 << 24)
                };
                let before = self.get(o);
                let next = ((before & !lane) | v) & mask;
                self.regs.insert(o, next);
                if next & en == 0 {
                    self.supply_due[i] = None;
                    self.regs
                        .insert(o + 8 - i as u32 * 4, self.get(o + 8 - i as u32 * 4) & !flag);
                } else if before & en == 0 {
                    self.supply_due[i] = a.position.checked_add(256);
                }
            }
            (SysKind::PwrH5, 0x24) => {
                self.regs.insert(0x24, ((self.get(0x24) & !lane) | v) & 1);
            }
            (SysKind::PwrH5, 0x10) => {
                let request = ((self.get(o) & !lane) | v) & 0x30;
                if request != self.get(o) {
                    self.regs.insert(o, request);
                    self.regs.insert(0x14, self.get(0x14) & !0x2008);
                    // Nominal settling interval in HCLK positions, not a calibrated voltage ramp.
                    self.transition = a.position.checked_add(256);
                }
            }
            (SysKind::PwrH5 | SysKind::DbgmcuH5, _) => {}
            (SysKind::DbgmcuU5, 0 | 0xfc..)
            | (SysKind::DbgmcuF4, 0)
            | (SysKind::SyscfgU5, 0x20) => {}
            (SysKind::SyscfgU5, 0x1c) => {
                self.regs.insert(o, v & !0x300);
                self.update_cc();
            }
            (SysKind::Icache, 0) => {
                self.regs.insert(o, v & !2);
                if v & 2 != 0 {
                    self.regs.insert(4, (self.get(4) & !1) | 2);
                }
                if v & 1 != 0 {
                    self.log.push((
                        a.position,
                        "enabled (functional only: no cache timing model)".into(),
                    ));
                }
            }
            (SysKind::Icache, 12) => {
                self.regs.insert(4, self.get(4) & !(v & 6));
            }
            (SysKind::Dcache, 0) => {
                let mut sr = self.get(4);
                if v & 2 != 0 {
                    sr |= 2;
                }
                if v & (1 << 11) != 0 {
                    sr |= 16;
                }
                self.regs.insert(4, sr & !9);
                self.regs.insert(0, v & !(2 | (1 << 11)));
                if v & 1 != 0 {
                    self.log.push((
                        a.position,
                        "enabled (functional only: no cache timing model)".into(),
                    ));
                }
            }
            (SysKind::Dcache, 4 | 0x10..=0x24) => {}
            (SysKind::Dcache, 12) => {
                self.regs.insert(4, self.get(4) & !(v & 0x16));
            }
            (SysKind::Ramcfg, o) if o % 0x40 == 0 => {
                if v & 256 != 0 {
                    self.log.push((a.position, format!("SRAM{} erase requested (completes at once; RAM contents not cleared in the model)", o / 0x40 + 1)));
                }
                self.regs.insert(o, v & !256);
            }
            (SysKind::Vrefbuf, 0) => {
                self.regs.insert(o, v & 0x37);
            }
            _ => {
                self.regs.insert(o, v);
            }
        }
        Ok(Effects::default())
    }
    fn access_limitation(&self, o: u32, value: Option<u32>, a: Access) -> Option<AccessLimitation> {
        match (self.params.kind, o & !3, value) {
            (SysKind::DbgmcuH5, 0, None)
            | (SysKind::PwrH5, 0 | 4 | 0x10 | 0x14 | 0x20 | 0x24 | 0x28 | 0x38 | 0x3c, None)
            | (SysKind::PwrH5, 0 | 0x10 | 0x20 | 0x24 | 0x38, Some(_)) => return None,
            (SysKind::PwrH5, 0x14, Some(_)) | (SysKind::DbgmcuH5, 0, Some(_)) => {
                return Some(AccessLimitation::ReadOnlyWriteIgnored)
            }
            (SysKind::PwrH5 | SysKind::DbgmcuH5, _, _) => {
                return Some(AccessLimitation::RegisterNotModeled)
            }
            _ => {}
        }
        if self.params.kind.register_storage() {
            return Some(AccessLimitation::RegisterPlaceholder);
        }
        let v = super::access::payload(value?, o, a.width);
        if !self.clock_on {
            return Some(AccessLimitation::ClockDisabledWrite);
        }
        let partial = match self.params.kind {
            SysKind::Icache | SysKind::Dcache => o & !3 == 0 && v & (3 | (1 << 11)) != 0,
            SysKind::Ramcfg => (o & !3).is_multiple_of(0x40) && v & 256 != 0,
            SysKind::DbgmcuU5 | SysKind::DbgmcuF4 | SysKind::DbgmcuH5 => o & !3 != 0 && v != 0,
            _ => false,
        };
        partial.then_some(AccessLimitation::RegisterStoredOnly)
    }
}
impl Timed for SysBlock {
    fn next_deadline(&self) -> Option<u64> {
        self.supply_due
            .iter()
            .flatten()
            .copied()
            .chain(self.transition)
            .min()
    }
    fn on_deadline(&mut self) -> Effects {
        let Some(now) = self.next_deadline() else {
            return Effects::default();
        };
        for (i, reg, bit) in [(0, 0x28, 16), (1, 0x3c, 24)] {
            if self.supply_due[i] == Some(now) {
                self.supply_due[i] = None;
                self.regs.insert(reg, self.get(reg) | (1 << bit));
                return Effects::default();
            }
        }
        if self.transition.take().is_some() && self.params.kind == SysKind::PwrH5 {
            self.regs
                .insert(0x14, 0x2008 | ((self.get(0x10) & 0x30) << 10));
        }
        Effects::default()
    }
}
impl Resettable for SysBlock {
    fn reset(&mut self, _now: u64) {
        let (on, hsi) = (self.clock_on, self.hsi_on);
        *self = Self::new(self.params.clone());
        self.set_clock(on, hsi);
    }
}
