//! Core-owned SCS timing and exception arbitration. No Machine or process globals.
use super::{ArchError, IrqState, Nvic};
/// Read-only implementation registers, independent of CPUID overrides.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CoreFeatures {
    pub systick_calib: u32,
    pub pfr: [u32; 2],
    pub mvfr: [u32; 3],
}

#[derive(Clone, Debug)]
pub(super) struct System {
    pub actlr: u32,
    pub afsr: u32,
    pub dfsr: u32,
    pub cpuid: u32,
    pub features: Option<CoreFeatures>,
    pub mpu: super::mpu::MpuState,
    pub mmfar: u32,
    pub fpdscr: u32,
    pub now: u64,
    pub vtor: u32,
    pub active: Vec<usize>,
    pub exceptions: [IrqState; 16],
    pub group: u32,
    pub scr: u32,
    pub ccr: u32,
    pub shcsr: u32,
    pub cfsr: u32,
    pub bfar: u32,
    pub hfsr: u32,
    pub csr: u32,
    pub reload: u32,
    pub current: u32,
    pub tick_at: u64,
    gated: bool,
    pub demcr: u32,
    pub dwt: u32,
    pub cycles: u32,
    pub cpacr: u32,
    pub fpccr: u32,
}
impl Default for System {
    fn default() -> Self {
        Self {
            now: 0,
            mpu: Default::default(),
            mmfar: 0,
            fpdscr: 0,
            actlr: 0,
            dfsr: 0,
            afsr: 0,
            cpuid: 0x410fc241,
            features: None,
            vtor: 0x08000000,
            active: vec![],
            exceptions: [IrqState {
                enabled: true,
                ..Default::default()
            }; 16],
            group: 0,
            scr: 0,
            ccr: 0x200,
            shcsr: 0,
            cfsr: 0,
            bfar: 0,
            hfsr: 0,
            csr: 0,
            reload: 0,
            current: 0,
            tick_at: 0,
            gated: false,
            demcr: 0,
            dwt: 0x40000000,
            cycles: 0,
            cpacr: 0,
            fpccr: 0xc0000000,
        }
    }
}
impl Nvic {
    pub(crate) fn set_features(&mut self, features: CoreFeatures) {
        self.system.features = Some(features);
    }
    pub(crate) fn set_cpuid(&mut self, id: u32) {
        self.system.cpuid = id;
        self.system.mpu.select(id);
    }
    pub fn mpu(&self) -> &super::mpu::MpuState {
        &self.system.mpu
    }
    pub(crate) fn usersetmpend(&self) -> bool {
        self.system.ccr & 2 != 0
    }
    pub fn pend_svc(
        &mut self,
        primask: bool,
        basepri: u8,
        faultmask: bool,
    ) -> Result<(), ArchError> {
        if faultmask || matches!(self.current_exception(), 2 | 3) {
            return Err(ArchError::InvalidState("SVC escalation lockup"));
        }
        let target = if primask
            || self.basepri_blocks(11, basepri)
            || self
                .system
                .active
                .iter()
                .any(|&a| self.preempt_priority(11) >= self.preempt_priority(a))
        {
            self.system.hfsr |= 1 << 30;
            3
        } else {
            11
        };
        self.pend_exception(target);
        Ok(())
    }
    fn exc(&self, e: usize) -> Option<&IrqState> {
        if e < 16 {
            self.system.exceptions.get(e)
        } else {
            self.lines.get(e - 16)
        }
    }
    fn exc_mut(&mut self, e: usize) -> Option<&mut IrqState> {
        if e < 16 {
            self.system.exceptions.get_mut(e)
        } else {
            self.lines.get_mut(e - 16)
        }
    }
    pub(super) fn priority(&self, e: usize) -> i32 {
        match e {
            2 => -2,
            3 => -1,
            _ => i32::from(self.exc(e).unwrap().priority),
        }
    }
    pub(super) fn preempt_priority(&self, e: usize) -> i32 {
        let p = self.priority(e);
        if p < 0 {
            p
        } else {
            p & !((1 << ((self.system.group + 1).min(8))) - 1)
        }
    }
    pub(super) fn basepri_blocks(&self, e: usize, basepri: u8) -> bool {
        basepri != 0
            && self.priority(e) >= 0
            && self.preempt_priority(e)
                >= (i32::from(basepri) & !((1 << ((self.system.group + 1).min(8))) - 1))
    }
    pub fn pend_exception(&mut self, e: usize) {
        if matches!(e, 2..=6 | 11 | 12 | 14 | 15) {
            self.system.exceptions[e].pend(self.system.scr, &mut self.pending_event);
        }
    }
    pub fn pending_exception(&self, primask: bool, basepri: u8, faultmask: bool) -> Option<usize> {
        (2..self.lines.len() + 16)
            .filter(|&e| {
                let l = self.exc(e).unwrap();
                let p = self.priority(e);
                l.enabled
                    && l.pending
                    && !l.active
                    && (!faultmask || e == 2)
                    && (!primask || p < 0)
                    && !self.basepri_blocks(e, basepri)
                    && self
                        .system
                        .active
                        .iter()
                        .all(|&a| self.preempt_priority(e) < self.preempt_priority(a))
            })
            .min_by_key(|&e| (self.priority(e), e))
    }
    pub fn activate_exception(&mut self, e: usize) -> Result<(), ArchError> {
        let l = self.exc_mut(e).ok_or(ArchError::InvalidIrq(e))?;
        if !l.enabled || !l.pending || l.active {
            return Err(ArchError::InvalidState("exception not eligible"));
        }
        l.pending = false;
        l.active = true;
        self.system.active.push(e);
        Ok(())
    }
    pub fn complete_exception(&mut self, e: usize) -> Result<(), ArchError> {
        if self.system.active.last() != Some(&e) {
            return Err(ArchError::InvalidState("exception return not LIFO"));
        }
        let scr = self.system.scr;
        let l = self.exc_mut(e).unwrap();
        l.active = false;
        if l.source_level {
            let mut event = false;
            l.pend(scr, &mut event);
            self.pending_event |= event;
        }
        self.system.active.pop();
        Ok(())
    }
    pub(crate) fn set_vector_base(&mut self, base: u32) {
        self.system.vtor = base;
    }
    pub fn vector_base(&self) -> u32 {
        self.system.vtor
    }
    pub fn current_exception(&self) -> usize {
        *self.system.active.last().unwrap_or(&0)
    }
    pub(crate) fn deep_requested(&self) -> bool {
        self.system.scr & 4 != 0
    }
    pub(crate) fn gate_core(&mut self, stop: bool) {
        self.system.gated = stop;
    }
    pub fn next_deadline(&self) -> Option<u64> {
        if self.system.gated {
            return None;
        }
        let s = &self.system;
        if s.csr & 1 == 0 || s.reload == 0 {
            return None;
        }
        let div = if s.csr & 4 != 0 { 1 } else { 8 };
        let ticks = if s.current == 0 {
            s.reload + 1
        } else {
            s.current
        };
        s.tick_at.checked_add(u64::from(ticks) * div)
    }
    pub fn advance_to(&mut self, now: u64) {
        let s = &mut self.system;
        assert!(now >= s.now);
        if s.gated {
            s.tick_at = s.tick_at.saturating_add(now - s.now);
            s.now = now;
            return;
        }
        if s.demcr & (1 << 24) != 0 && s.dwt & 1 != 0 {
            s.cycles = s.cycles.wrapping_add((now - s.now) as u32);
        }
        s.now = now;
        if s.csr & 1 == 0 {
            s.tick_at = now;
            return;
        }
        let div = if s.csr & 4 != 0 { 1 } else { 8 };
        let mut n = (now - s.tick_at) / div;
        s.tick_at += n * div;
        if s.reload == 0 {
            s.current = 0;
            return;
        }
        let first = if s.current == 0 {
            u64::from(s.reload) + 1
        } else {
            u64::from(s.current)
        };
        if n >= first {
            n -= first;
            s.csr |= 65536;
            if s.csr & 2 != 0 {
                s.exceptions[15].pend(s.scr, &mut self.pending_event);
            }
            n %= u64::from(s.reload) + 1;
            s.current = if n == 0 { 0 } else { s.reload + 1 - n as u32 };
        } else if s.current == 0 {
            if n > 0 {
                s.current = s.reload + 1 - n as u32;
            }
        } else {
            s.current -= n as u32;
        }
    }
    pub fn read_effectful(&mut self, address: u64, width: usize) -> Result<u32, ArchError> {
        let v = self.read(address, width)?;
        if address & !3 == 0xe000e010 {
            self.system.csr &= !65536;
        }
        Ok(v)
    }
    pub(super) fn system_read(&self, address: u64, width: usize) -> Option<Result<u32, ArchError>> {
        let o = address & !3;
        let s = &self.system;
        let v = match o {
            0xe000e004 => self.lines.len().div_ceil(32) as u32 - 1,
            0xe000e008 => s.actlr,
            0xe000e010 => s.csr,
            0xe000e014 => s.reload,
            0xe000e018 => s.current,
            0xe000e01c => s.features.map_or(0x40000000, |f| f.systick_calib),
            0xe000ed40..=0xe000ed44 => s.features?.pfr[((o - 0xe000ed40) / 4) as usize],
            0xe000ef40..=0xe000ef48 => s.features?.mvfr[((o - 0xe000ef40) / 4) as usize],
            0xe000ed00 => s.cpuid,
            0xe000ed04 => {
                self.current_exception() as u32
                    | ((self.pending_exception(false, 0, false).unwrap_or(0) as u32) << 12)
                    | if s.active.len() <= 1 { 1 << 11 } else { 0 }
                    | if self.lines.iter().any(|l| l.pending) {
                        1 << 22
                    } else {
                        0
                    }
                    | if s.exceptions[14].pending { 1 << 28 } else { 0 }
                    | if s.exceptions[15].pending { 1 << 26 } else { 0 }
            }
            0xe000ed08 => s.vtor,
            0xe000ed0c => 0xfa050000 | (s.group << 8),
            0xe000ed10 => s.scr,
            0xe000ed14 => s.ccr,
            0xe000ed18..=0xe000ed20 => (0..4).fold(0, |v, i| {
                v | (u32::from(s.exceptions[4 + (o - 0xe000ed18) as usize + i].priority) << (8 * i))
            }),
            0xe000ed24 => s.shcsr,
            0xe000ed28 => s.cfsr,
            0xe000ed30 => s.dfsr,
            0xe000ed34 => s.mmfar,
            0xe000ef3c => s.fpdscr,
            0xe000ed90..=0xe000edc4 => s.mpu.read(o)?,
            0xe000ed3c => s.afsr,
            0xe000ed38 => s.bfar,
            0xe000ed2c => s.hfsr,
            0xe000ed88 => s.cpacr,
            0xe000ef34 => s.fpccr,
            0xe000edfc => s.demcr,
            0xe0001000 => s.dwt,
            0xe0001004 => s.cycles,
            _ => return None,
        };
        Some(if !matches!(width, 1 | 2 | 4) {
            Err(ArchError::UnsupportedWidth(width))
        } else if !address.is_multiple_of(width as u64) {
            Err(ArchError::UnsupportedRegister(address))
        } else {
            Ok((v >> ((address & 3) * 8))
                & if width == 4 {
                    u32::MAX
                } else {
                    (1 << (width * 8)) - 1
                })
        })
    }
    pub(super) fn system_write(
        &mut self,
        address: u64,
        value: u32,
        width: usize,
    ) -> Option<Result<(), ArchError>> {
        if self.system_read(address, width).is_none() && address != 0xe000ef00 {
            return None;
        }
        let old = match self.system_read(address & !3, 4) {
            Some(Ok(v)) => v,
            Some(Err(e)) => return Some(Err(e)),
            None => 0,
        };
        if !matches!(width, 1 | 2 | 4) {
            return Some(Err(ArchError::UnsupportedWidth(width)));
        }
        if !address.is_multiple_of(width as u64) {
            return Some(Err(ArchError::UnsupportedRegister(address)));
        }
        let shift = (address & 3) * 8;
        let mask = if width == 4 {
            u32::MAX
        } else {
            ((1 << (width * 8)) - 1) << shift
        };
        let v = (old & !mask) | ((value << shift) & mask);
        let s = &mut self.system;
        match address & !3 {
            0xe000e008 => s.actlr = v & 0x307,
            0xe000e010 => {
                s.csr = (s.csr & 65536) | (v & 7);
                s.tick_at = s.now;
            }
            0xe000e014 => s.reload = v & 0xffffff,
            0xe000e018 => {
                s.current = 0;
                s.csr &= !65536;
                s.tick_at = s.now;
            }
            0xe000ed04 => {
                for (e, set, clear) in [(2, 31, 0), (14, 28, 27), (15, 26, 25)] {
                    if v & (1 << set) != 0 {
                        s.exceptions[e].pend(s.scr, &mut self.pending_event);
                    }
                    if clear != 0 && v & (1 << clear) != 0 {
                        s.exceptions[e].pending = false;
                    }
                }
            }
            0xe000ed08 => s.vtor = v & !127,
            0xe000ed0c => {
                if v >> 16 == 0x05fa {
                    s.group = (v >> 8) & 7;
                    self.reset_requested |= v & 4 != 0;
                }
            }
            0xe000ed10 => s.scr = v,
            0xe000ed14 => s.ccr = v,
            0xe000ed18..=0xe000ed20 => {
                for i in 0..4 {
                    s.exceptions[4 + ((address & !3) - 0xe000ed18) as usize + i].priority =
                        (v >> (i * 8)) as u8 & 0xf0;
                }
            }
            0xe000ed24 => s.shcsr = v,
            0xe000ed28 => s.cfsr &= !v,
            0xe000ed2c => s.hfsr &= !v,
            0xe000ed30 => s.dfsr &= !(v & mask & 0x1f),
            0xe000ed34 => s.mmfar = v,
            0xe000ef3c => s.fpdscr = v & 0x07c0_0000,
            o @ 0xe000ed90..=0xe000edc4 => s.mpu.write(o, v),
            0xe000ed3c => s.afsr &= !(v & mask),
            0xe000ed38 => s.bfar = v,
            0xe000ed88 => s.cpacr = v,
            // Eager frames: ASPEN is honored; LSPEN is readable, LSPACT stays clear.
            0xe000ef34 => s.fpccr = v & 0xc0000000,
            0xe000edfc => s.demcr = v & 0x010f07f1,
            0xe0001000 => s.dwt = (s.dwt & 0xf0000000) | (v & 1),
            0xe0001004 => s.cycles = v,
            0xe000ef00 => {
                if let Some(l) = self.lines.get_mut((v & 511) as usize) {
                    l.pend(s.scr, &mut self.pending_event);
                }
            }
            _ => {}
        }
        Some(Ok(()))
    }
}
