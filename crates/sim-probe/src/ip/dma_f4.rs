//! STM32F4 stream DMA (RM0090 chapter 10). Each item owns one read and one
//! write on the machine bus; consuming the peripheral request on the read must
//! not strand the write. FIFO/burst settings do not batch bus transactions.
use super::{
    access,
    gpdma::{DmaEffects, DmaOperation, Transaction},
};
use crate::{component::*, diagnostics::SoftWarningKind};

const EN: u32 = 1;
const CIRC: u32 = 1 << 8;
const PINC: u32 = 1 << 9;
const MINC: u32 = 1 << 10;
const PINCOS: u32 = 1 << 15;
const DBM: u32 = 1 << 18;
const CT: u32 = 1 << 19;
const CR_MASK: u32 = 0x0fef_ffff; // bit 20 and bits 31:28 are reserved
const DMDIS: u32 = 1 << 2;
const FEIE: u32 = 1 << 7;
const FCR_RESET: u32 = 0x21;
const FEIF: u32 = 1;
const TEIF: u32 = 1 << 3;
const HTIF: u32 = 1 << 4;
const TCIF: u32 = 1 << 5;
const FLAG_SHIFT: [u32; 4] = [0, 6, 16, 22];

#[derive(Clone, Copy, Debug, Default)]
struct Stream {
    cr: u32,
    ndtr: u16,
    par: u32,
    mar: [u32; 2],
    fcr: u32,
    flags: u32,
    ndtr_init: u16,
    cur_par: u32,
    cur_mar: [u32; 2],
    pending_write: Option<u32>,
}

impl Stream {
    fn reload(&mut self) {
        self.ndtr = self.ndtr_init;
        self.cur_par = self.par;
        self.cur_mar = self.mar;
        self.pending_write = None;
    }

    fn control(&mut self, value: u32) {
        if self.cr & EN != 0 {
            if value & EN == 0 {
                self.cr &= !EN;
                self.pending_write = None;
                self.flags |= TCIF;
            }
        } else {
            self.cr = value & CR_MASK;
            if self.cr & EN != 0 {
                self.ndtr_init = self.ndtr;
                self.reload();
                if self.ndtr == 0 {
                    self.cr &= !EN;
                }
            }
        }
    }
    fn direction(&self) -> u32 {
        (self.cr >> 6) & 3
    }
    fn request(&self, s: usize) -> usize {
        s * 8 + ((self.cr >> 25) & 7) as usize
    }
    fn bank(&self) -> usize {
        usize::from(self.cr & (DBM | CT) == DBM | CT)
    }
    fn widths(&self) -> (u8, u8) {
        // Reserved encoding 3 never produces an unsupported bus width.
        let width = |shift: u32| 1u8 << ((self.cr >> shift) & 3).min(2);
        (width(11), width(13))
    }
    fn operation(&self) -> DmaOperation {
        let (pw, mw) = self.widths();
        let periph = (self.cur_par, pw);
        let memory = (self.cur_mar[self.bank()], mw);
        let (src, dst) = if self.direction() == 1 {
            (memory, periph)
        } else {
            (periph, memory)
        };
        match self.pending_write {
            Some(value) => DmaOperation::Write {
                address: dst.0,
                width: dst.1,
                value: value & width_mask(dst.1),
            },
            None => DmaOperation::Read {
                address: src.0,
                width: src.1,
            },
        }
    }
}

fn width_mask(bytes: u8) -> u32 {
    u32::MAX >> (32 - 8 * bytes)
}

#[derive(Clone, Debug)]
pub struct DmaF4 {
    streams: [Stream; 8],
    clock: bool,
    // A DMA write can target another stream's control register on this bus.
    // Invalidating that stream must not discard the writer's own commit.
    generation: [u64; 8],
    pub(crate) warning: Option<SoftWarningKind>,
}
impl Default for DmaF4 {
    fn default() -> Self {
        Self::new()
    }
}
impl DmaF4 {
    pub fn new() -> Self {
        Self {
            streams: [Stream {
                fcr: FCR_RESET,
                ..Stream::default()
            }; 8],
            clock: true,
            generation: [0; 8],
            warning: None,
        }
    }
    pub fn set_clock(&mut self, on: bool) {
        if self.clock != on {
            self.generation = self.generation.map(|g| g.wrapping_add(1));
        }
        self.clock = on;
    }
    pub fn irq(&self, port: u8) -> bool {
        self.clock
            && self.streams.get(usize::from(port)).is_some_and(|s| {
                // TC/HT/TE/DME flags are one bit above their corresponding CR enables.
                s.flags & ((s.cr & 0x1e) << 1) != 0 || (s.flags & FEIF != 0 && s.fcr & FEIE != 0)
            })
    }
    pub(crate) fn listens(&self, req: u8) -> bool {
        let idx = usize::from(req / 8);
        let s = &self.streams[idx];
        s.cr & EN != 0 && s.request(idx) == usize::from(req)
    }
    pub(crate) fn active(&self) -> bool {
        self.clock && self.streams.iter().any(|s| s.cr & EN != 0)
    }
    pub fn plan(&self, levels: &[bool; 64]) -> Option<Transaction> {
        if !self.clock {
            return None;
        }
        let (idx, s) = self
            .streams
            .iter()
            .enumerate()
            .filter(|(idx, s)| {
                s.cr & EN != 0
                    && s.ndtr != 0
                    && s.direction() != 3
                    && (s.pending_write.is_some() || s.direction() == 2 || levels[s.request(*idx)])
            })
            .max_by_key(|(idx, s)| ((s.cr >> 16) & 3, std::cmp::Reverse(*idx)))?;
        Some(Transaction::data(idx, s.operation(), self.generation[idx]))
    }
    pub fn commit(&mut self, tx: Transaction, result: Result<u32, ()>) -> DmaEffects {
        let mut effects = DmaEffects::default();
        let Some(s) = self.streams.get_mut(tx.channel) else {
            return effects;
        };
        let generation = &mut self.generation[tx.channel];
        if !self.clock
            || !tx.is_current_data(*generation)
            || s.cr & EN == 0
            || tx.operation != s.operation()
        {
            return effects;
        }
        *generation = generation.wrapping_add(1);
        let Ok(value) = result else {
            let address = match tx.operation {
                DmaOperation::Read { address, .. } | DmaOperation::Write { address, .. } => address,
                DmaOperation::Boundary => unreachable!(),
            };
            self.warning = Some(SoftWarningKind::DmaTransferError {
                channel: tx.channel as u8,
                address,
            });
            s.flags |= TEIF;
            s.pending_write = None;
            s.cr &= !EN;
            return effects;
        };
        let req = (s.direction() != 2).then(|| s.request(tx.channel) as u8);
        match tx.operation {
            DmaOperation::Read { width, .. } => {
                s.pending_write = Some(value & width_mask(width));
                if s.direction() == 0 {
                    effects.ack = req;
                }
            }
            DmaOperation::Write { .. } => {
                s.pending_write = None;
                if s.direction() == 1 {
                    effects.ack = req;
                }
                let (pw, mw) = s.widths();
                if s.cr & PINC != 0 {
                    let step = if s.cr & PINCOS != 0 && s.fcr & DMDIS != 0 {
                        4
                    } else {
                        pw
                    };
                    s.cur_par = s.cur_par.wrapping_add(u32::from(step));
                }
                if s.cr & MINC != 0 {
                    let p = &mut s.cur_mar[s.bank()];
                    *p = p.wrapping_add(u32::from(mw));
                }
                s.ndtr -= 1;
                if s.ndtr_init >= 2 && s.ndtr == s.ndtr_init / 2 {
                    s.flags |= HTIF;
                }
                if s.ndtr == 0 {
                    s.flags |= TCIF;
                    effects.done = req;
                    if s.cr & (CIRC | DBM) != 0 {
                        if s.cr & DBM != 0 {
                            s.cr ^= CT;
                        }
                        s.reload();
                    } else {
                        s.cr &= !EN;
                    }
                }
            }
            DmaOperation::Boundary => unreachable!(),
        }
        effects
    }
    fn decode(o: u32) -> Option<(usize, u32)> {
        (0x10..0xd0)
            .contains(&o)
            .then(|| (((o - 0x10) / 0x18) as usize, (o - 0x10) % 0x18))
    }
    fn image(&self, o: u32) -> u32 {
        if o == 0 || o == 4 {
            return self.streams[o as usize..o as usize + 4]
                .iter()
                .zip(FLAG_SHIFT)
                .fold(0, |v, (s, shift)| v | s.flags << shift);
        }
        let Some((idx, r)) = Self::decode(o) else {
            return 0;
        };
        let s = &self.streams[idx];
        match r {
            0 => s.cr,
            4 => u32::from(s.ndtr),
            8 => s.par,
            12 => s.mar[0],
            16 => s.mar[1],
            20 => s.fcr,
            _ => unreachable!(),
        }
    }
}
impl MmioDevice for DmaF4 {
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        access::check(o, a, 0x400)?;
        Ok(access::extract(self.image(o & !3), o, a.width))
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        self.peek(o, a)
    }
    fn write(&mut self, offset: u32, value: u32, a: Access) -> Result<Effects, AccessError> {
        access::check(offset, a, 0x400)?;
        if !self.clock {
            return Ok(Effects::default());
        }
        let o = offset & !3;
        let lane = access::payload(u32::MAX, offset, a.width);
        let bits = access::payload(value, offset, a.width);
        if matches!(o, 8 | 12) {
            let first = (o - 8) as usize;
            for (s, shift) in self.streams[first..first + 4].iter_mut().zip(FLAG_SHIFT) {
                s.flags &= !(bits >> shift);
            }
        } else if let Some((idx, r)) = Self::decode(o) {
            let v = (self.image(o) & !lane) | bits;
            let s = &mut self.streams[idx];
            if r == 0 {
                if (s.cr ^ v) & EN != 0 {
                    self.generation[idx] = self.generation[idx].wrapping_add(1);
                }
                s.control(v);
            } else if s.cr & EN == 0 {
                match r {
                    4 => s.ndtr = v as u16,
                    8 => s.par = v,
                    12 => s.mar[0] = v,
                    16 => s.mar[1] = v,
                    20 => s.fcr = 0x20 | (v & (FEIE | DMDIS | 3)),
                    _ => unreachable!(),
                }
            }
        }
        Ok(Effects::default())
    }
    fn access_limitation(&self, _: u32, v: Option<u32>, _: Access) -> Option<AccessLimitation> {
        (!self.clock && v.is_some()).then_some(AccessLimitation::ClockDisabledWrite)
    }
}
impl Resettable for DmaF4 {
    fn reset(&mut self, _: u64) {
        *self = Self {
            clock: self.clock,
            generation: self.generation.map(|g| g.wrapping_add(1)),
            ..Self::new()
        };
    }
}
