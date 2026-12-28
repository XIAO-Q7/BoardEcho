//! H5 nonsecure main Flash (TZEN=0). No option-byte, OTP or EDATA writes.
//! Only a deadline publishes a memory operation. The host executor owns storage.
use super::{access, flash_f4::FlashOperation, wallclock::WallClock};
use crate::component::*;
use crate::flash_map::{Activity, Unit};
const BANK: u32 = 0x100000;
const SECTOR: u32 = 8192;
const EOP: u32 = 1 << 16;
const FLAGS: u32 = 0xff0000;
const SEQUENCE: u32 = 1 << 18;
const STROBE: u32 = 1 << 19;
const INCONSISTENT: u32 = 1 << 20;
const LOCK: u32 = 1;
const PG: u32 = 2;
const START: u32 = 32;
#[derive(Debug, Clone)]
struct Buffer {
    base: u32,
    data: [u8; 16],
    valid: u16,
    erased: bool,
}
#[derive(Debug, Clone)]
struct Pending {
    until: f64,
    offset: u32,
    length: u32,
    op: FlashOperation,
}
#[derive(Debug, Clone)]
pub struct FlashH5 {
    pub(crate) base: u32,
    acr: u32,
    cr: u32,
    sr: u32,
    key: u8,
    clock: WallClock,
    buffer: Option<Buffer>,
    pending: Option<Pending>,
    completed: Vec<FlashOperation>,
    limits: Vec<(u32, AccessLimitation)>,
}
impl FlashH5 {
    pub fn new(base: u32) -> Self {
        Self {
            base,
            acr: 0x13,
            cr: LOCK,
            sr: 0,
            key: 0,
            clock: WallClock::default(),
            buffer: None,
            pending: None,
            completed: vec![],
            limits: vec![],
        }
    }
    pub(crate) fn set_time(&mut self, position: u64, seconds: f64, hz: u64) {
        self.clock = WallClock {
            position,
            seconds,
            hz,
        };
    }
    pub(crate) fn take_operations(&mut self) -> Vec<FlashOperation> {
        std::mem::take(&mut self.completed)
    }
    pub(crate) fn take_limits(&mut self) -> Vec<(u32, AccessLimitation)> {
        std::mem::take(&mut self.limits)
    }
    pub(crate) fn locked(&self) -> bool {
        self.cr & LOCK != 0
    }
    pub(crate) fn units(&self, capacity: u64) -> Vec<Unit> {
        (0..2 * BANK)
            .step_by(SECTOR as usize)
            .take_while(|&o| u64::from(o) < capacity)
            .map(|offset| {
                let activity = if let Some(op) = &self.pending {
                    if (op.offset..op.offset + op.length).contains(&offset)
                        || op.offset / SECTOR == offset / SECTOR
                    {
                        Some(if op.length == 16 {
                            Activity::Program
                        } else {
                            Activity::Erase
                        })
                    } else {
                        None
                    }
                } else {
                    self.buffer
                        .as_ref()
                        .filter(|q| (q.base - self.base) / SECTOR == offset / SECTOR)
                        .map(|_| Activity::Staging)
                };
                Unit {
                    bank: Some(1 + offset / BANK),
                    number: offset % BANK / SECTOR,
                    offset,
                    size: SECTOR,
                    activity,
                    protected: false,
                    changed: false,
                    blank: false,
                }
            })
            .collect()
    }
    fn error(&mut self, flag: u32) {
        self.buffer = None;
        self.sr |= flag;
    }
    fn start(&mut self, now: u64, op: FlashOperation) {
        // Nominal timings, deliberately separate from HCLK. Not silicon calibration.
        let (address, length, delay) = match &op {
            FlashOperation::Write { address, .. } => (*address, 16, 80e-6),
            FlashOperation::Fill {
                address, length, ..
            } => (
                *address,
                *length,
                if *length == SECTOR { 0.002 } else { 0.2 },
            ),
        };
        self.pending = Some(Pending {
            op,
            offset: address - self.base,
            length,
            until: self.clock.at(now) + delay,
        });
        self.limits
            .push((0x28, AccessLimitation::FlashTimingApproximation));
    }
    fn erase(&mut self, now: u64) {
        let bank = (self.cr >> 31) * BANK;
        let (off, length) = match self.cr & 0x800e {
            4 => (bank + ((self.cr >> 6) & 127) * SECTOR, SECTOR),
            8 => (bank, BANK),
            0x8000 => (0, BANK * 2),
            _ => return self.error(SEQUENCE),
        };
        self.start(
            now,
            FlashOperation::Fill {
                address: self.base + off,
                length,
                value: 255,
            },
        );
    }
    pub(crate) fn program(
        &mut self,
        address: u32,
        data: &[u8],
        old: &[u8],
        now: u64,
    ) -> Result<(), AccessError> {
        let n = data.len();
        if address < self.base
            || u64::from(address) + n as u64 > u64::from(self.base) + u64::from(2 * BANK)
        {
            return Err(AccessError::UnknownRegister(address));
        }
        let off = (address & 15) as usize;
        if self.pending.is_some() || self.cr & (LOCK | PG) != PG || self.sr & (FLAGS & !EOP) != 0 {
            self.error(SEQUENCE);
            return Ok(());
        }
        if !matches!(n, 1 | 2 | 4 | 8 | 16)
            || off + n > 16
            || n != old.len()
            || !off.is_multiple_of(n)
        {
            self.error(STROBE);
            return Ok(());
        }
        let b = self.buffer.get_or_insert_with(|| Buffer {
            base: address & !15,
            data: [255; 16],
            valid: 0,
            erased: true,
        });
        let mask = (((1u32 << n) - 1) << off) as u16;
        if b.base != address & !15 {
            self.error(SEQUENCE);
        } else if b.valid & mask != 0 {
            self.error(STROBE);
        } else {
            b.valid |= mask;
            b.erased &= old.iter().all(|&x| x == 255);
            b.data[off..off + n].copy_from_slice(data);
            if b.valid == u16::MAX {
                let b = self.buffer.take().unwrap();
                if !b.erased && b.data != [0; 16] {
                    self.error(INCONSISTENT);
                } else {
                    self.start(
                        now,
                        FlashOperation::Write {
                            address: b.base,
                            data: b.data.to_vec(),
                        },
                    );
                }
            }
        }
        Ok(())
    }
    fn reg(&self, o: u32) -> u32 {
        match o {
            0 => self.acr,
            0x1c | 0x2c => 1,
            0x20 => {
                self.sr
                    | u32::from(self.pending.is_some())
                    | (u32::from(self.buffer.is_some()) << 1)
            }
            0x28 => self.cr,
            _ => 0,
        }
    }
}
impl MmioDevice for FlashH5 {
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        access::check(o, a, 0x400)?;
        Ok(access::extract(self.reg(o & !3), o, a.width))
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        self.peek(o, a)
    }
    fn write(&mut self, o: u32, value: u32, a: Access) -> Result<Effects, AccessError> {
        access::check(o, a, 0x400)?;
        let bits = access::payload(value, o, a.width);
        let reg = o & !3;
        let v = (self.reg(reg) & !access::payload(!0, o, a.width)) | bits;
        match reg {
            0 => self.acr = v & 0x13f,
            4 if self.locked() => match (self.key, bits) {
                (0, 0x45670123) => self.key = 1,
                (1, 0xcdef89ab) => {
                    self.cr &= !LOCK;
                    self.key = 0;
                }
                _ => {
                    self.key = 2;
                    self.limits.push((4, AccessLimitation::WriteProtected));
                }
            },
            0x30 => self.sr &= !(bits & FLAGS),
            0x28 if !self.locked() && self.pending.is_none() => {
                self.cr = v & 0x80ff9fcf;
                if self.cr & (PG | LOCK) != PG {
                    self.buffer = None;
                }
                if bits & 16 != 0 && self.cr & PG != 0 && !self.locked() {
                    // FW: unspecified lanes stay erased. Only drive the supplied lanes;
                    // remaining bytes in the backing store must not be programmed to one.
                    if let Some(b) = self.buffer.take() {
                        if b.erased {
                            self.start(
                                a.position,
                                FlashOperation::Write {
                                    address: b.base,
                                    data: b.data.to_vec(),
                                },
                            );
                        } else {
                            self.error(INCONSISTENT);
                        }
                    } else {
                        self.error(SEQUENCE);
                    }
                } else if !self.locked() && bits & START != 0 {
                    self.erase(a.position);
                }
            }
            _ => {}
        }
        Ok(Effects::default())
    }
    fn access_limitation(&self, o: u32, v: Option<u32>, _: Access) -> Option<AccessLimitation> {
        match (o & !3, v) {
            (0, Some(_)) => Some(AccessLimitation::FlashTimingApproximation),
            (0x28, Some(_)) if self.locked() || self.pending.is_some() => {
                Some(AccessLimitation::WriteProtected)
            }
            (0x20, Some(_)) => Some(AccessLimitation::ReadOnlyWriteIgnored),

            (0 | 4 | 0x1c | 0x20 | 0x28 | 0x30, _) => None,
            _ => Some(AccessLimitation::RegisterNotModeled),
        }
    }
}
impl Timed for FlashH5 {
    fn next_deadline(&self) -> Option<u64> {
        self.clock.deadline(self.pending.as_ref()?.until)
    }
    fn on_deadline(&mut self) -> Effects {
        if let Some(p) = self.pending.take() {
            self.completed.push(p.op);
            self.sr |= EOP;
        }
        Effects::default()
    }
}
impl IrqSource for FlashH5 {
    fn irq_level(&self) -> bool {
        self.cr & self.sr & FLAGS != 0
    }
}
impl Resettable for FlashH5 {
    fn reset(&mut self, _: u64) {
        *self = Self {
            clock: self.clock,
            ..Self::new(self.base)
        };
    }
}
