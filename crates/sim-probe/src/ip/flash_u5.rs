//! STM32U585 nonsecure flash sequencer. The runtime applies each authorized
//! operation to program memory; a partial quad-word never becomes visible.
use super::{access, flash_f4::FlashOperation, wallclock::WallClock};
use crate::component::*;

const PAGE: u32 = 8192;
const BANK: u32 = 128 * PAGE;
const LOCK: u32 = 1 << 31;
const OPTLOCK: u32 = 1 << 30;
const STRT: u32 = 1 << 16;
const EOPIE: u32 = 1 << 24;
const ERRIE: u32 = 1 << 25;
const ERRORS: u32 = 0x20fa;
// Silicon-calibrated (STM32U585CI): factory unprotected WRPxAR/WRPxBR read 0xFF80_FFFF
// (PSTRT=0x7F > PEND=0x00, UNLOCK=1, reserved bits 1).
const WRP_RESET: u32 = 0xff80_ffff;

#[derive(Clone, Debug, Default)]
struct Quad {
    base: u32,
    words: u8,
    data: [u8; 16],
    erased: bool,
}

#[derive(Clone, Debug)]
pub struct FlashU5 {
    pub(crate) base: u32,
    acr: u32,
    cr: u32,
    sr: u32,
    eccr: u32,
    opsr: u32,
    options: [u32; 12],
    keys: [u8; 2], // 0: first key, 1: second key, 2: locked out until reset
    quad: Option<Quad>,
    busy: Option<f64>,
    clock: WallClock,
    operations: Vec<FlashOperation>,
    log: Vec<(u64, String)>,
    limits: Vec<(u32, AccessLimitation)>,
}
impl FlashU5 {
    pub fn new(base: u32) -> Self {
        Self {
            base,
            acr: 0,
            cr: LOCK | OPTLOCK,
            sr: 0,
            eccr: 0,
            opsr: 0,
            options: [
                0, 15, 15, 0, 0xff00ff00, 0x0f00ffff, WRP_RESET, WRP_RESET, 0xff00ff00, 0x0f00ffff,
                WRP_RESET, WRP_RESET,
            ],
            keys: [0; 2],
            quad: None,
            busy: None,
            clock: WallClock::default(),
            operations: vec![],
            log: vec![],
            limits: vec![],
        }
    }

    pub fn take_log(&mut self) -> Vec<(u64, String)> {
        std::mem::take(&mut self.log)
    }

    pub fn irq_level(&self) -> bool {
        self.cr & EOPIE != 0 && self.sr & 1 != 0 || self.cr & ERRIE != 0 && self.sr & ERRORS != 0
    }
    fn key(&mut self, option: bool, v: u32, now: u64) {
        let i = usize::from(option);
        let (lock, a, b) = if option {
            (OPTLOCK, 0x08192a3b, 0x4c5d6e7f)
        } else {
            (LOCK, 0x45670123, 0xcdef89ab)
        };
        if self.keys[i] == 2 || option && self.cr & LOCK != 0 {
            return;
        }
        match (self.keys[i], self.cr & lock != 0, v) {
            (0, true, x) if x == a => self.keys[i] = 1,
            (1, true, x) if x == b => {
                self.keys[i] = 0;
                self.cr &= !lock;
            }
            _ => {
                self.keys[i] = 2;
                self.cr |= lock;
                self.quad = None;
                self.log
                    .push((now, "Incorrect flash key: locked until reset".into()));
                self.limits.push((
                    if option { 0x10 } else { 8 },
                    AccessLimitation::WriteProtected,
                ));
            }
        }
    }
    fn protected(&self, bank: u32, page: u32) -> bool {
        (0..2).any(|area| {
            let v = self.options[6 + 4 * bank as usize + area];
            // Inactive SVD reset image; an explicit zero protects page zero.
            v != WRP_RESET && (v & 127..=(v >> 16) & 127).contains(&page)
        })
    }
    pub(crate) fn locked(&self) -> bool {
        self.cr & LOCK != 0
    }
    pub(crate) fn units(&self, capacity: u64) -> Vec<crate::flash_map::Unit> {
        use crate::flash_map::{Activity, Unit};
        let op = self.opsr >> 29;
        let selected_bank = self.opsr >> 21 & 1;
        let selected_page = (self.opsr % BANK) / PAGE;
        (0..2 * BANK)
            .step_by(PAGE as usize)
            .take_while(|&off| u64::from(off) < capacity)
            .map(|offset| {
                let bank = offset / BANK;
                let number = offset % BANK / PAGE;
                let activity = if self.busy.is_some() {
                    match op {
                        5 => Some(Activity::Erase),
                        4 if selected_bank == bank => Some(Activity::Erase),
                        3 if selected_bank == bank && selected_page == number => {
                            Some(Activity::Erase)
                        }
                        1 if selected_bank == bank && selected_page == number => {
                            Some(Activity::Program)
                        }
                        _ => None,
                    }
                } else if self.quad.as_ref().is_some_and(|q| {
                    q.base
                        .checked_sub(self.base)
                        .is_some_and(|a| a / PAGE == offset / PAGE)
                }) {
                    Some(Activity::Staging)
                } else {
                    None
                };
                Unit {
                    bank: Some(bank + 1),
                    number,
                    offset,
                    size: PAGE,
                    protected: self.protected(bank, number),
                    activity,
                    blank: false,
                    changed: false,
                }
            })
            .collect()
    }
    fn error(&mut self, flag: u32) {
        self.sr |= flag;
        self.quad = None;
        if self.busy.is_none() {
            self.cr &= !STRT;
        }
    }
    fn start(&mut self, off: u32, code: u32, now: u64, duration: f64) {
        self.log.push((
            now,
            format!("Flash operation {code} at {:#010x}", self.base + off),
        ));
        self.opsr = (code << 29) | ((off / BANK) << 21) | (off % BANK);
        self.busy = Some(self.clock.at(now) + duration);
        self.limits
            .push((0x28, AccessLimitation::FlashTimingApproximation));
    }
    fn complete(&mut self, now: u64) {
        if self
            .busy
            .is_some_and(|end| self.clock.at(now) + 1e-12 >= end)
        {
            self.busy = None;
            self.cr &= !STRT;
            if self.cr & EOPIE != 0 {
                self.sr |= 1;
            }
        }
    }
    fn erase(&mut self, now: u64) {
        let banks = (self.cr >> 2 & 1) | ((self.cr >> 15 & 1) << 1);
        let page = self.cr >> 3 & 127;
        let bank = self.cr >> 11 & 1;
        let per = self.cr & 2 != 0;
        if self.cr & 1 != 0 || per == (banks != 0) {
            self.error(1 << 7);
            return;
        }
        let (offset, len, code) = if per {
            (bank * BANK + page * PAGE, PAGE, 3)
        } else {
            match banks {
                1 => (0, BANK, 4),
                2 => (BANK, BANK, 4),
                _ => (0, 2 * BANK, 5),
            }
        };
        if (offset / PAGE..(offset + len) / PAGE).any(|p| self.protected(p / 128, p % 128)) {
            self.error(16);
            return;
        }
        for off in (offset..offset + len).step_by(BANK as usize) {
            self.operations.push(FlashOperation::Fill {
                address: self.base + off,
                length: len.min(BANK),
                value: 0xff,
            });
        }
        self.start(offset, code, now, 0.0015 * f64::from(len / PAGE));
    }

    fn reg(&self, o: u32) -> u32 {
        match o {
            0 => self.acr,
            0x20 => {
                self.sr
                    | (u32::from(self.busy.is_some()) << 16)
                    | (u32::from(self.quad.is_some()) << 17)
            }
            0x28 => self.cr,
            0x2c => LOCK,
            0x30 => self.eccr,
            0x34 => self.opsr,
            0x40..=0x6c => self.options[((o - 0x40) / 4) as usize],
            _ => 0,
        }
    }
}
impl MmioDevice for FlashU5 {
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        access::check(o, a, 0x400)?;
        Ok(access::extract(self.reg(o & !3), o, a.width))
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        self.complete(a.position);
        self.peek(o, a)
    }
    fn write(&mut self, o: u32, v: u32, a: Access) -> Result<Effects, AccessError> {
        access::check(o, a, 0x400)?;
        self.complete(a.position);
        let bits = access::payload(v, o, a.width);
        let oword = o & !3;
        let v = (self.reg(oword) & !access::payload(u32::MAX, o, a.width)) | bits;
        match oword {
            0 => self.acr = v & 0x790f,
            8 | 0x10 => self.key(oword == 0x10, bits, a.position),
            0x20 => self.sr &= !(bits & (ERRORS | 1)),
            0x28 if self.cr & LOCK == 0 && self.busy.is_none() => {
                self.cr = (self.cr & OPTLOCK) | (v & 0xcb03_cbff);
                if self.cr & (LOCK | 1) != 1 {
                    self.quad = None;
                }
                if self.cr & LOCK != 0 {
                    self.cr &= !STRT;
                    if self.keys[1] == 1 {
                        self.keys[1] = 0;
                    }
                } else if bits & STRT != 0 {
                    self.erase(a.position);
                }
            }
            0x30 => self.eccr = v,
            0x40..=0x6c if self.cr & (OPTLOCK | LOCK) == 0 => {
                let i = ((oword - 0x40) / 4) as usize;
                self.options[i] = v;
            }
            _ => {}
        }
        Ok(Effects::default())
    }
}
impl Timed for FlashU5 {
    fn next_deadline(&self) -> Option<u64> {
        self.clock.deadline(self.busy?)
    }
    fn on_deadline(&mut self) -> Effects {
        if let Some(t) = self.next_deadline() {
            self.complete(t);
        }
        Effects::default()
    }
}
impl Resettable for FlashU5 {
    fn reset(&mut self, _: u64) {
        *self = Self {
            clock: self.clock,
            ..Self::new(self.base)
        };
    }
}

impl FlashU5 {
    pub fn set_time(&mut self, position: u64, seconds: f64, hz: u64) {
        self.clock = WallClock {
            position,
            seconds,
            hz,
        };
    }
    pub fn program(
        &mut self,
        address: u32,
        data: &[u8],
        old: &[u8],
        now: u64,
    ) -> Result<(), AccessError> {
        let off = address
            .checked_sub(self.base)
            .filter(|&o| o < 2 * BANK)
            .ok_or(AccessError::UnknownRegister(address))?;
        self.complete(now);
        if self.cr & LOCK != 0 || self.cr & 1 == 0 || self.busy.is_some() {
            self.error(128);
        } else if data.len() != 4 || old.len() != 4 {
            self.error(64);
        } else if address & 3 != 0 {
            self.error(32);
        } else if self.protected(off / BANK, off % BANK / PAGE) {
            self.error(16);
        } else {
            let q = self.quad.get_or_insert_with(|| Quad {
                base: address & !15,
                erased: true,
                ..Quad::default()
            });
            let n = q.words as usize * 4;
            if address != q.base + n as u32 {
                self.error(128);
                return Ok(());
            }
            q.data[n..n + 4].copy_from_slice(data);
            q.erased &= old == [255; 4];
            q.words += 1;
            if q.words == 4 {
                let q = self.quad.take().unwrap();
                if !q.erased && q.data != [0; 16] {
                    self.error(8);
                } else {
                    self.operations.push(FlashOperation::Write {
                        address: q.base,
                        data: q.data.to_vec(),
                    });
                    self.start(q.base - self.base, 1, now, 60e-6);
                }
            }
        }
        Ok(())
    }
    pub fn take_operations(&mut self) -> Vec<FlashOperation> {
        std::mem::take(&mut self.operations)
    }
    pub fn take_limits(&mut self) -> Vec<(u32, AccessLimitation)> {
        std::mem::take(&mut self.limits)
    }
}

#[cfg(test)]
#[path = "flash_u5_tests.rs"]
mod tests;
