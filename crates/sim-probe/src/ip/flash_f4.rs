//! F42x/43x 2 MiB dual-bank Flash, adapted from project-owned flash_f4.rs.
//! Memory changes are immediate; BSY uses legacy datasheet typical times. CPU
//! stalls, OTP/PCROP and persistent option bytes remain explicitly unmodeled.
use super::wallclock::WallClock;
use crate::component::*;

const LOCK: u32 = 1 << 31;
const STRT: u32 = 1 << 16;
const EOPIE: u32 = 1 << 24;
const ERRIE: u32 = 1 << 25;
const OPT_RESET: u32 = 0x0fff_aaed;
const OPT1_RESET: u32 = 0x0fff_0000;
const ERASE16: [f64; 4] = [0.400, 0.300, 0.250, 0.230];
const ERASE64: [f64; 4] = [1.200, 0.700, 0.550, 0.490];
const ERASE128: [f64; 4] = [2.0, 1.3, 1.0, 0.875];
const MASS: [f64; 4] = [16.0, 11.0, 8.0, 6.9];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FlashOperation {
    Write {
        address: u32,
        data: Vec<u8>,
    },
    Fill {
        address: u32,
        length: u32,
        value: u8,
    },
}
#[derive(Clone, Debug)]
pub struct FlashF4 {
    pub(crate) base: u32,
    acr: u32,
    cr: u32,
    sr: u32,
    opt: u32,
    opt1: u32,
    keys: [bool; 2],
    lockout: [bool; 2],
    busy: Option<(f64, bool)>,
    // Display-only: accepted sectors in this BSY interval. CR can change mid-operation.
    active_erase: u32,
    active_program: u32,
    clock: WallClock,
    operations: Vec<FlashOperation>,
    log: Vec<(u64, String)>,
    limits: Vec<(u32, AccessLimitation)>,
}
fn sector(n: u32) -> (u32, u32) {
    let (bank, k) = (n / 12, n % 12);
    let offset = match k {
        0..=3 => k * 0x4000,
        4 => 0x10000,
        _ => 0x20000 * (k - 4),
    };
    let length = match k {
        0..=3 => 0x4000,
        4 => 0x10000,
        _ => 0x20000,
    };
    (bank * 0x100000 + offset, length)
}
fn sector_of(offset: u32) -> u32 {
    let (bank, offset) = (offset / 0x100000, offset % 0x100000);
    bank * 12
        + match offset {
            0..=0xffff => offset / 0x4000,
            0x10000..=0x1ffff => 4,
            _ => 4 + offset / 0x20000,
        }
}
impl FlashF4 {
    pub fn new(base: u32) -> Self {
        Self {
            base,
            acr: 0,
            cr: LOCK,
            sr: 0,
            opt: OPT_RESET,
            opt1: OPT1_RESET,
            keys: [false; 2],
            lockout: [false; 2],
            busy: None,
            active_erase: 0,
            active_program: 0,
            clock: WallClock::default(),
            operations: Vec::new(),
            log: Vec::new(),
            limits: Vec::new(),
        }
    }
    pub fn set_time(&mut self, position: u64, seconds: f64, hz: u64) {
        self.clock = WallClock {
            position,
            seconds,
            hz,
        };
    }
    pub fn take_operations(&mut self) -> Vec<FlashOperation> {
        std::mem::take(&mut self.operations)
    }
    pub fn take_log(&mut self) -> Vec<(u64, String)> {
        std::mem::take(&mut self.log)
    }
    pub fn take_limits(&mut self) -> Vec<(u32, AccessLimitation)> {
        std::mem::take(&mut self.limits)
    }
    pub fn irq_level(&self) -> bool {
        self.sr & 1 != 0 && self.cr & EOPIE != 0 || self.sr & 2 != 0 && self.cr & ERRIE != 0
    }
    fn psize(&self) -> usize {
        ((self.cr >> 8) & 3) as usize
    }
    fn protected(&self, n: u32) -> bool {
        (if n < 12 { self.opt } else { self.opt1 }) & (1 << (16 + n % 12)) == 0
    }
    pub(crate) fn locked(&self) -> bool {
        self.cr & LOCK != 0
    }
    pub(crate) fn units(&self, capacity: u64) -> Vec<crate::flash_map::Unit> {
        use crate::flash_map::{Activity, Unit};
        (0..24)
            .map(|number| {
                let (offset, size) = sector(number);
                let bit = 1 << number;
                let activity = match (self.active_erase & bit != 0, self.active_program & bit != 0)
                {
                    (true, true) => Some(Activity::Both),
                    (true, false) => Some(Activity::Erase),
                    (false, true) => Some(Activity::Program),
                    _ => None,
                };
                Unit {
                    bank: Some(number / 12 + 1),
                    number,
                    offset,
                    size,
                    protected: self.protected(number),
                    activity,
                    blank: false,
                    changed: false,
                }
            })
            .take_while(|u| u64::from(u.offset) < capacity)
            .collect()
    }
    fn error(&mut self, flags: u32) {
        self.sr |= flags;
        if self.cr & ERRIE != 0 {
            self.sr |= 2;
        }
    }
    fn note(&mut self, now: u64, offset: u32, limitation: AccessLimitation, message: &str) {
        self.limits.push((offset, limitation));
        self.log.push((now, message.into()));
    }
    // Keep the same completion predicate as a real SR read. Near the
    // deadline leave a real tail for ceil conversion and clock re-anchoring.
    pub(crate) fn busy_through(&self, position: u64) -> bool {
        self.busy
            .is_some_and(|(t, _)| self.clock.at(position) + 1e-12 < t)
    }
    fn complete(&mut self, now: u64) {
        if let Some((until, erase)) = self.busy {
            if self.clock.at(now) + 1e-12 >= until {
                self.busy = None;
                self.active_erase = 0;
                self.active_program = 0;
                if self.cr & EOPIE != 0 {
                    self.sr |= 1;
                }
                if erase {
                    self.cr &= !STRT;
                }
            }
        }
    }
    fn start(&mut self, now: u64, duration: f64, erase: bool) {
        self.note(
            now,
            16,
            AccessLimitation::FlashTimingApproximation,
            "Flash changes immediately; typical BSY duration without CPU same-bank stalls",
        );
        let seconds = self.clock.at(now);
        let from = self.busy.map_or(seconds, |(end, _)| end.max(seconds));
        self.busy = Some((from + duration, erase || self.busy.is_some_and(|(_, e)| e)));
    }
    fn key(&mut self, offset: u32, value: u32, now: u64) {
        let i = usize::from(offset == 8);
        let (first, second) = if i == 1 {
            (0x0819_2a3b, 0x4c5d_6e7f)
        } else {
            (0x4567_0123, 0xcdef_89ab)
        };
        let locked = if i == 1 {
            self.opt & 1 != 0
        } else {
            self.cr & LOCK != 0
        };
        if locked && !self.lockout[i] && !self.keys[i] && value == first {
            self.keys[i] = true;
            return;
        }
        if locked && !self.lockout[i] && self.keys[i] && value == second {
            self.keys[i] = false;
            if i == 1 {
                self.opt &= !1;
            } else {
                self.cr &= !LOCK;
            }
            self.log.push((now, format!("FLASH key bank {i} unlocked")));
            return;
        }
        self.keys[i] = false;
        self.lockout[i] = true;
        if i == 1 {
            self.opt |= 1;
        } else {
            self.cr |= LOCK;
        }
        self.note(
            now,
            offset,
            AccessLimitation::WriteProtected,
            "wrong Flash key sequence: locked until reset",
        );
        self.note(
            now,
            offset,
            AccessLimitation::RegisterStoredOnly,
            "wrong Flash key bus error is not raised by the legacy model",
        );
    }
    fn erase(&mut self, now: u64) {
        let ps = self.psize();
        if ps == 3 {
            self.note(
                now,
                16,
                AccessLimitation::RegisterStoredOnly,
                "PSIZE x64 external VPP uses legacy typical timings",
            );
        }
        let (ser, mer, mer1) = (self.cr & 2 != 0, self.cr & 4 != 0, self.cr & 0x8000 != 0);
        if ser && (mer || mer1) {
            self.error(16);
            self.cr &= !STRT;
            return;
        }
        let (sectors, duration): (Vec<u32>, f64) = if mer || mer1 {
            (
                (0..24)
                    .filter(|n| if *n < 12 { mer } else { mer1 })
                    .collect(),
                MASS[ps],
            )
        } else if ser {
            let snb = (self.cr >> 3) & 31;
            let n = match snb {
                0..=11 => snb,
                16..=27 => snb - 4,
                _ => {
                    self.error(16);
                    self.cr &= !STRT;
                    return;
                }
            };
            let duration = match sector(n).1 {
                0x4000 => ERASE16[ps],
                0x10000 => ERASE64[ps],
                _ => ERASE128[ps],
            };
            (vec![n], duration)
        } else {
            self.note(
                now,
                16,
                AccessLimitation::RegisterStoredOnly,
                "STRT without SER or MER: legacy no operation",
            );
            self.cr &= !STRT;
            return;
        };
        if sectors.iter().any(|n| self.protected(*n)) {
            self.error(16);
            self.cr &= !STRT;
            return;
        }
        for n in sectors {
            self.active_erase |= 1 << n;
            let (offset, length) = sector(n);
            self.operations.push(FlashOperation::Fill {
                address: self.base + offset,
                length,
                value: 0xff,
            });
        }
        self.log.push((
            now,
            format!("Flash erase started; legacy busy {duration} seconds, CPU not stalled"),
        ));
        self.start(now, duration, true);
    }
    pub fn program(
        &mut self,
        address: u32,
        data: &[u8],
        old: &[u8],
        now: u64,
    ) -> Result<(), AccessError> {
        let len = u32::try_from(data.len()).map_err(|_| AccessError::UnsupportedWidth)?;
        if data.len() != old.len() || !matches!(len, 1 | 2 | 4 | 8) {
            return Err(AccessError::UnsupportedWidth);
        }
        if address
            .checked_sub(self.base)
            .and_then(|o| o.checked_add(len))
            .is_none_or(|end| end > 0x200000)
        {
            return Err(AccessError::UnknownRegister(address));
        }
        self.complete(now);
        if self.cr & LOCK != 0 || self.cr & 1 == 0 {
            self.error(128);
            self.note(
                now,
                address,
                AccessLimitation::WriteProtected,
                "Flash store without programming enabled: lost, PGSERR set",
            );
            return Ok(());
        }
        let ps = self.psize();
        let size_ok = if ps == 3 {
            self.note(
                now,
                16,
                AccessLimitation::RegisterStoredOnly,
                "PSIZE x64 external VPP: legacy accepts word stores",
            );
            len == 4 || len == 8
        } else {
            len == 1 << ps
        };
        let mut errors = 0;
        if !size_ok {
            errors |= 64;
        }
        if (address & 15) + len > 16 {
            errors |= 32;
        }
        if self.protected(sector_of(address - self.base)) {
            errors |= 16;
        }
        if errors != 0 {
            self.error(errors);
            self.log.push((
                now,
                format!("Flash program 0x{address:08x} refused: flags=0x{errors:x}"),
            ));
            return Ok(());
        }
        self.operations.push(FlashOperation::Write {
            address,
            data: data.iter().zip(old).map(|(d, o)| d & o).collect(),
        });
        self.log.push((
            now,
            format!("Flash program 0x{address:08x}, {len} bytes: old AND new"),
        ));
        self.active_program |= 1 << sector_of(address - self.base);
        self.start(now, 16e-6, false);
        Ok(())
    }
    fn reg(&self, offset: u32) -> u32 {
        match offset {
            0 => self.acr,
            12 => self.sr | if self.busy.is_some() { 1 << 16 } else { 0 },
            16 => self.cr,
            20 => self.opt,
            24 => self.opt1,
            _ => 0,
        }
    }
}
impl MmioDevice for FlashF4 {
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        super::access::check(o, a, 0x400)?;
        Ok(super::access::extract(self.reg(o & !3), o, a.width))
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        super::access::check(o, a, 0x400)?;
        self.complete(a.position);
        self.peek(o, a)
    }
    fn write(&mut self, o: u32, v: u32, a: Access) -> Result<Effects, AccessError> {
        super::access::check(o, a, 0x400)?;
        self.complete(a.position);
        let v = super::access::payload(v, o, a.width);
        match o & !3 {
            0 => {
                let lanes = super::access::payload(u32::MAX, o, a.width);
                self.acr = ((self.acr & !lanes) | v) & 0x1f0f;
            }
            4 | 8 => self.key(o & !3, v, a.position),
            12 => self.sr &= !(v & 0x1f3),
            16 => {
                if self.cr & LOCK != 0 {
                    if v & !LOCK != 0 {
                        self.note(
                            a.position,
                            16,
                            AccessLimitation::WriteProtected,
                            "FLASH_CR locked: write ignored",
                        );
                    }
                } else {
                    self.cr = (self.cr & STRT) | (v & 0x0300_83ff);
                    if v & LOCK != 0 {
                        self.cr |= LOCK;
                        self.keys[0] = false;
                    }
                    if v & STRT != 0 {
                        self.cr |= STRT;
                        self.erase(a.position);
                    }
                }
            }
            20 | 24 => {
                if self.opt & 1 != 0 {
                    if v & !1 != self.reg(o & !3) & !1 {
                        self.note(
                            a.position,
                            o & !3,
                            AccessLimitation::WriteProtected,
                            "Flash option registers locked",
                        );
                    }
                } else if o & !3 == 24 {
                    self.opt1 = v & 0x0fff_0000;
                } else {
                    self.opt = v & 0xcfff_fffc;
                    if v & 1 != 0 {
                        self.opt |= 1;
                        self.keys[1] = false;
                    }
                    if (v ^ OPT_RESET) & 0xc000_fffc != 0 || v & 2 != 0 {
                        self.note(a.position, 20, AccessLimitation::RegisterStoredOnly, "option controls stored; programming is immediate and not persistent across reset");
                    }
                }
            }
            _ => {}
        }
        Ok(Effects::default())
    }
    fn access_limitation(
        &self,
        o: u32,
        _value: Option<u32>,
        _a: Access,
    ) -> Option<AccessLimitation> {
        (o & !3 > 24).then_some(AccessLimitation::RegisterNotModeled)
    }
}
impl Timed for FlashF4 {
    fn next_deadline(&self) -> Option<u64> {
        self.busy.and_then(|(t, _)| self.clock.deadline(t))
    }
    fn on_deadline(&mut self) -> Effects {
        if let Some(t) = self.next_deadline() {
            self.complete(t);
        }
        Effects::default()
    }
}
impl Resettable for FlashF4 {
    fn reset(&mut self, now: u64) {
        let clock = WallClock {
            position: now,
            seconds: self.clock.at(now),
            hz: self.clock.hz,
        };
        *self = Self::new(self.base);
        self.clock = clock;
    }
}

#[test]
fn flash_map_tracks_accepted_bank_and_sector_even_if_cr_changes() {
    use crate::flash_map::Activity;
    let mut f = FlashF4::new(0x08000000);
    let a = Access {
        position: 0,
        width: Width::Word,
    };
    for key in [0x45670123, 0xcdef89ab] {
        f.write(4, key, a).unwrap();
    }
    let map = |f: &FlashF4| f.units(0x200000);
    assert!(!f.locked());
    f.write(16, STRT | 2 | (16 << 3), a).unwrap();
    f.write(16, 1, a).unwrap();
    f.program(0x08010000, &[0x55], &[255], 0).unwrap();
    let units = map(&f);
    assert_eq!(units[12].activity, Some(Activity::Erase));
    assert_eq!(units[4].activity, Some(Activity::Program));
    assert_eq!(units.iter().filter(|u| u.activity.is_some()).count(), 2);
    f.on_deadline();
    assert!(map(&f).iter().all(|u| u.activity.is_none()));
    f.opt &= !(1 << 16);
    f.write(16, STRT | 2, a).unwrap();
    let units = map(&f);
    assert!(units[0].protected && units[0].activity.is_none());
}

#[test]
fn acr_writes_replace_only_addressed_writable_lanes() {
    let mut flash = FlashF4::new(0x0800_0000);
    for (offset, width, value, expected) in [
        (0, Width::Word, 0x700, 0x700),
        (0, Width::Byte, 0xf5, 0x705),
        (1, Width::Byte, 0xff, 0x1f05),
        (2, Width::Half, 0xffff, 0x1f05),
        (0, Width::Half, 0xe103, 0x103),
        (0, Width::Word, 2, 2),
    ] {
        flash
            .write(offset, value, Access { width, position: 0 })
            .unwrap();
        assert_eq!(
            flash.peek(
                0,
                Access {
                    width: Width::Word,
                    position: 0
                }
            ),
            Ok(expected)
        );
    }
}
