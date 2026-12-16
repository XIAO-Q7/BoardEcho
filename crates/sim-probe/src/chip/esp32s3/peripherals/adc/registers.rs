use super::{Error, IO, IRQ_MASK};
use crate::fabric::digital::Drive;
// (reset of ADC-owned bits, writable ADC-owned bits, echoed read-only bits).
pub(super) fn apb_field(off: usize) -> Option<(u32, u32, u32)> {
    Some(match off {
        0 => (0x40000000, 0xdf800002, 0),
        4 | 0x18 | 0x28 | 0x38 => (0, 0, 0),
        8 => (0, 0xfc000000, 0),
        0xc => (0xff0808, 0xffffff, 0),
        0x10 | 0x14 | 0x40 | 0x60 | 0x64 | 0x78 => (0, 0, u32::MAX),
        0x1c | 0x20 | 0x24 | 0x2c | 0x30 | 0x34 => (0, 0xffffff, 0),
        0x3c => (0, 1 << 31, 0),
        0x44 | 0x48 => (0x3ffed, 0x7fffffff, 0),
        0x58 => (0, 0xc8000000, 0),
        0x5c | 0x68 => (0, IRQ_MASK, 0),
        0x6c => (255, 0xc000ffff, 0),
        0x70 => (0, 0xfff00, 0),
        0x3fc => (0x02101180, u32::MAX, 0),
        _ => return None,
    })
}
pub(super) fn sens_field(off: usize) -> Option<(u32, u32, u32)> {
    Some(match off {
        0 => (0x20040002, 0x37fc00ff, 0),
        0x24 => (0x40050002, 0x67ff00ff, 0),
        4 | 0x28 => (0, 0, u32::MAX),
        8 => (0, 0xff000000, 0),
        0x2c => (0x07020200, 0xffffff00, 7),
        0xc | 0x30 => (0, 0xfffe0000, 0x1ffff),
        0x10 | 0x34 | 0x3c => (0, 0, 0),
        0x14 | 0x38 => (u32::MAX, u32::MAX, 0),
        0x18 => (0x000a000a, u32::MAX, 0),
        0x1c => (0x000a0000, 0xffff007f, 0),
        0x40 => (0, 0x3fffff, 0x3fc00000),
        0x44 | 0x48 | 0x4c => (0, 0x3fffff, 0),
        0x50 => (0x19000, 0x1fff000, 0x1ff),
        0x54 => (0x4002, 0x7fff, 0),
        0x104 => (0, 0xa8000000, 0),
        0x108 => (0, 0x6a000000, 0),
        _ => return None,
    })
}
#[derive(Clone, PartialEq)]
pub(super) struct RtcIo {
    pad: [u32; 22],
    frozen: [u32; 22],
    frozen_drive: [Drive; 22],
    out: u32,
    ext0: u8,
    driver: u32,
    enable: u32,
}
fn pad_mask(i: usize) -> u32 {
    if i < 15 {
        0x787fe000
    } else {
        0x180fe000
    }
}
impl Default for RtcIo {
    fn default() -> Self {
        Self {
            pad: std::array::from_fn(|i| {
                0x40000000
                    | match i {
                        0 | 2 | 4 | 5 | 19 | 20 => 1 << 28,
                        1 | 3 | 6 => 1 << 27,
                        _ => 0,
                    }
            }),
            frozen: [0; 22],
            frozen_drive: [Drive::HighZ; 22],
            out: 0,
            ext0: 0,
            driver: 0,
            enable: 0,
        }
    }
}
impl RtcIo {
    fn drive(&self, pin: usize) -> Drive {
        let bit = 1 << (10 + pin);
        if self.enable & bit == 0 {
            Drive::HighZ
        } else if self.out & bit == 0 {
            Drive::Low
        } else if self.driver & (1 << pin) != 0 {
            Drive::HighZ
        } else {
            Drive::High
        }
    }
    pub(super) fn handles(a: u64) -> bool {
        matches!(
            a.checked_sub(IO),
            Some(0..=0x14 | 0x28..=0x7c | 0x84..=0xdc)
        ) && a & 3 == 0
    }
    pub(super) fn peek(&self, a: u64) -> Option<u32> {
        Some(match a - IO {
            0xdc => u32::from(self.ext0) << 27,
            0 => self.out,
            0xc => self.enable,
            4 | 8 | 0x10 | 0x14 => 0,
            n @ 0x28..=0x7c => (self.driver >> ((n - 0x28) / 4) & 1) << 2,
            n @ 0x84..=0xd8 => self.pad[((n - 0x84) / 4) as usize],
            _ => return None,
        })
    }
    pub(super) fn write(&mut self, a: u64, v: u32) -> Result<(), Error> {
        match a - IO {
            0xdc if v & 0x07ffffff == 0 && v >> 27 < 22 => self.ext0 = (v >> 27) as u8,
            n @ (0 | 4 | 8 | 0xc | 0x10 | 0x14) if v & !0xfffffc00 == 0 => {
                let latch = if n < 0xc {
                    &mut self.out
                } else {
                    &mut self.enable
                };
                match n % 0xc {
                    0 => *latch = v,
                    4 => *latch |= v,
                    _ => *latch &= !v,
                }
            }
            n @ 0x28..=0x7c if v & !4 == 0 => {
                let bit = 1 << ((n - 0x28) / 4);
                self.driver = (self.driver & !bit) | if v != 0 { bit } else { 0 };
            }
            n @ 0x84..=0xd8 => {
                let i = ((n - 0x84) / 4) as usize;
                let p = &mut self.pad[i];
                if (v ^ *p) & !pad_mask(i) != 0 {
                    return Err("unsupported RTCIO pad field");
                }
                *p = v;
            }
            _ => return Err("unsupported RTCIO write"),
        }
        Ok(())
    }
    pub(super) fn valid(&self) -> bool {
        self.ext0 < 22
            && self.driver >> 22 == 0
            && (self.out | self.enable) & !0xfffffc00 == 0
            && self
                .pad
                .iter()
                .zip(Self::default().pad)
                .enumerate()
                .all(|(i, (&x, y))| (x ^ y) & !pad_mask(i) == 0)
    }
}

impl super::Adc {
    pub(in crate::chip::esp32s3) fn ext0(&self) -> usize {
        usize::from(self.io.ext0)
    }
    pub(in crate::chip::esp32s3) fn hold_pads(&mut self, rise: u32) {
        for i in 0..22 {
            if rise & (1 << i) != 0 {
                self.io.frozen[i] = self.io.pad[i];
                self.io.frozen_drive[i] = self.io.drive(i);
            }
        }
    }
    pub(in crate::chip::esp32s3) fn rtc_pad(&self, i: usize, hold: u32) -> Option<(u32, Drive)> {
        if i >= 22 {
            return None;
        }
        let (cfg, drive) = if hold & (1 << i) != 0 {
            (self.io.frozen[i], self.io.frozen_drive[i])
        } else {
            (self.io.pad[i], self.io.drive(i))
        };
        (cfg >> 17 & 7 == 4).then_some((cfg, drive))
    }
}
