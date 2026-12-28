//! Circular rotation mode. Angle is signed Q1.31 in units of pi.
use super::access;
use crate::component::*;
use std::collections::VecDeque;
// atan(2^-i) * 2^31 / pi, rounded once. Fixed integers on both hosts.
const ANGLE: [i64; 32] = [
    536870912, 316933406, 167458907, 85004756, 42667331, 21354465, 10679838, 5340245, 2670163,
    1335087, 667544, 333772, 166886, 83443, 41722, 20861, 10430, 5215, 2608, 1304, 652, 326, 163,
    81, 41, 20, 10, 5, 3, 1, 1, 0,
];
// Reciprocal circular gain for groups of four rotations.
const GAIN: [i64; 8] = [
    1307460871, 1304079014, 1304065800, 1304065748, 1304065748, 1304065748, 1304065748, 1304065748,
];
fn rotate(angle: i32, modulus: i32, cycles: usize) -> [u32; 2] {
    let mut z = i64::from(angle);
    let mut x = (i64::from(modulus) * GAIN[cycles - 1]) >> 31;
    let mut y = 0;
    if z.abs() > 1 << 30 {
        x = -x;
        z -= z.signum() * (1 << 31);
    }
    for (i, theta) in ANGLE.iter().take(4 * cycles).enumerate() {
        let d = if z >= 0 { 1 } else { -1 };
        (x, y, z) = (x - d * (y >> i), y + d * (x >> i), z - d * theta);
    }
    [x, y].map(|v| v.clamp(i32::MIN.into(), i32::MAX.into()) as u32)
}
#[derive(Clone, Debug)]
pub struct Cordic {
    csr: u32,
    on: bool,
    angle: Option<i32>,
    modulus: i32,
    due: Option<u64>,
    out: VecDeque<u32>,
}
impl Default for Cordic {
    fn default() -> Self {
        Self {
            csr: 0x50,
            on: true,
            angle: None,
            modulus: i32::MAX,
            due: None,
            out: VecDeque::new(),
        }
    }
}
impl Cordic {
    pub fn set_clock(&mut self, on: bool, now: u64) {
        if on != self.on {
            if let Some(t) = self.due {
                self.due = Some(if on {
                    now.saturating_add(t)
                } else {
                    t.saturating_sub(now)
                });
            }
            self.on = on;
        }
    }
    fn ready(&self) -> bool {
        self.due.is_none() && !self.out.is_empty()
    }
    fn cycles(&self) -> usize {
        ((self.csr >> 4) & 15) as usize
    }
    fn supported(&self) -> bool {
        self.csr & 0xf <= 1 && self.csr & 0x700 == 0 && (1..=8).contains(&self.cycles())
    }
    pub fn dma_request(&self, port: u8) -> bool {
        self.on
            && match port {
                0 => self.csr & (1 << 17) != 0 && self.ready(),
                1 => {
                    self.csr & (1 << 18) != 0
                        && self.due.is_none()
                        && self.out.is_empty()
                        && self.supported()
                }
                _ => false,
            }
    }
    fn accept(&mut self, v: u32, now: u64) {
        if !self.supported() || self.due.is_some() || !self.out.is_empty() {
            return;
        }
        let angle = if self.csr & (1 << 22) != 0 {
            self.modulus = (v & 0xffff0000) as i32;
            (v << 16) as i32
        } else if self.csr & (1 << 20) != 0 {
            let Some(angle) = self.angle.take() else {
                self.angle = Some(v as i32);
                return;
            };
            self.modulus = v as i32;
            angle
        } else {
            v as i32
        };
        let mut result = rotate(angle, self.modulus, self.cycles());
        if self.csr & 1 != 0 {
            result.swap(0, 1);
        }
        if self.csr & (1 << 21) != 0 {
            self.out
                .push_back((result[0] >> 16) | (result[1] & 0xffff0000));
        } else {
            self.out.push_back(result[0]);
            if self.csr & (1 << 19) != 0 {
                self.out.push_back(result[1]);
            }
        }
        self.due = Some(now.saturating_add(self.cycles() as u64));
    }
}
impl MmioDevice for Cordic {
    fn peek(&self, o: u32, a: Access) -> Result<u32, AccessError> {
        access::check(o, a, 0x400)?;
        let v = match o & !3 {
            0 => self.csr | (u32::from(self.ready()) << 31),
            8 if self.ready() => self.out[0],
            _ => 0,
        };
        Ok(access::extract(v, o, a.width))
    }
    fn read(&mut self, o: u32, a: Access) -> Result<u32, AccessError> {
        let v = self.peek(o, a)?;
        if self.on && o & !3 == 8 && self.ready() {
            self.out.pop_front();
        }
        Ok(v)
    }
    fn write(&mut self, o: u32, v: u32, a: Access) -> Result<Effects, AccessError> {
        access::check(o, a, 0x400)?;
        if self.on {
            let bits = access::payload(v, o, a.width);
            match o & !3 {
                0 => self.csr = ((self.csr & !access::payload(!0, o, a.width)) | bits) & 0x7f07ff,
                4 => self.accept(bits, a.position),
                _ => (),
            }
        }
        Ok(Effects::default())
    }
    fn access_limitation(&self, o: u32, v: Option<u32>, _: Access) -> Option<AccessLimitation> {
        match (o & !3, v) {
            (0, Some(_)) if !self.supported() => Some(AccessLimitation::BitsNotModeled {
                bits: self.csr & 0x7ff,
            }),
            (0 | 4 | 8, _) => None,
            _ => Some(AccessLimitation::RegisterNotModeled),
        }
    }
}
impl IrqSource for Cordic {
    fn irq_level(&self) -> bool {
        self.on && self.csr & (1 << 16) != 0 && self.ready()
    }
}
impl Timed for Cordic {
    fn next_deadline(&self) -> Option<u64> {
        self.due.filter(|_| self.on)
    }
    fn on_deadline(&mut self) -> Effects {
        self.due = None;
        Effects::default()
    }
}
impl Resettable for Cordic {
    fn reset(&mut self, _: u64) {
        *self = Self {
            on: self.on,
            ..Default::default()
        };
    }
}
