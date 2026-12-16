//! ESP32-S3 SAR acquisition and temperature conversion. All apertures are driven
//! by the virtual clock; neither MMIO reads nor changes to board inputs advance it.
use super::{entropy::Entropy, gdma};
use std::collections::VecDeque;
mod digital;
mod registers;
mod rtc;
use registers::{apb_field, sens_field, RtcIo};
pub(in crate::chip::esp32s3) const APB: u64 = 0x6004_0000;
pub(in crate::chip::esp32s3) const SENS: u64 = 0x6000_8800;
const IO: u64 = 0x6000_8400;
const IRQ_MASK: u32 = 0xfc00_0000;
type Error = &'static str;

pub(in crate::chip::esp32s3) fn handles(a: u64) -> bool {
    (APB..APB + 4096).contains(&a) || (SENS..SENS + 1024).contains(&a) || RtcIo::handles(a)
}

#[derive(Clone, Copy)]
pub(in crate::chip::esp32s3) struct Env {
    pub apb_on: bool,
    pub apb: u64,
    pub pll: u64,
    pub rtc_clk: u32,
    pub awake: bool,
}
#[derive(Clone, Copy, PartialEq)]
struct Conversion {
    left: u64,
    value: u16,
}
#[derive(Clone, Copy, PartialEq)]
struct Sample {
    channel: u8,
    value: u16,
}
#[derive(Clone, PartialEq)]
struct Word {
    bits: u32,
    byte: u8,
    eof: bool,
}
#[derive(Clone, PartialEq, Default)]
struct Scanner {
    pointers: [u8; 2],
    alt: bool,
    rtc_turn: bool,
    count: u32,
    // Both countdowns are measured in numerator units of the controller period.
    trigger: u64,
    conversion: u64,
    period: u64,
    samples: [Option<Sample>; 2],
    history: [Option<u16>; 2],
    frame: u16,
    words: VecDeque<Word>,
    lost: u32,
    denied: u32,
    broken: bool,
}
#[derive(Clone, PartialEq)]
pub(in crate::chip::esp32s3) struct Adc {
    // At the eleven shared addresses these arrays contain ONLY the new-only bits.
    apb: [u32; 32],
    date: u32,
    sens: [u32; 67],
    io: RtcIo,
    mv: [Option<u32>; 20],
    mc: i32,
    readers: [Option<Conversion>; 2],
    temp: Option<Conversion>,
    scan: Scanner,
}
impl Default for Adc {
    fn default() -> Self {
        Self {
            apb: std::array::from_fn(|i| apb_field(i * 4).map_or(0, |f| f.0)),
            sens: std::array::from_fn(|i| sens_field(i * 4).map_or(0, |f| f.0)),
            date: 0x02101180,
            io: Default::default(),
            mv: [None; 20],
            mc: 25000,
            readers: [None; 2],
            temp: None,
            scan: Default::default(),
        }
    }
}
impl Adc {
    pub(in crate::chip::esp32s3) fn set_pad(
        &mut self,
        gpio: usize,
        mv: Option<u32>,
    ) -> Result<(), String> {
        if !(1..=20).contains(&gpio) || mv.is_some_and(|v| v > 3300) {
            return Err("ADC requires GPIO1..20 and 0..3300 mV or null".into());
        }
        self.mv[gpio - 1] = mv;
        Ok(())
    }
    pub(in crate::chip::esp32s3) fn set_die(&mut self, mc: i32) -> Result<(), String> {
        if !(-40000..=125000).contains(&mc) {
            return Err("die temperature must be -40000..125000 mC".into());
        }
        self.mc = mc;
        Ok(())
    }
    fn raw(&self, u: usize, c: usize, atten: u32) -> u16 {
        let f = [950, 1250, 1750, 3100][atten as usize];
        ((self.mv[10 * u + c].unwrap_or(0).min(f) * 4095 + f / 2) / f) as u16
    }
    pub(in crate::chip::esp32s3) fn reset_digital(&mut self) {
        self.apb = std::array::from_fn(|i| apb_field(i * 4).map_or(0, |f| f.0));
        self.date = 0x02101180;
        self.scan = Default::default();
    }
    pub(in crate::chip::esp32s3) fn reset(&mut self, rtc: bool) {
        self.reset_digital();
        if rtc {
            self.io = Default::default();
            self.sens = Self::default().sens;
            self.readers = [None; 2];
            self.temp = None;
        }
    }
    fn a(&self, off: usize, e: &Entropy) -> u32 {
        self.apb[off / 4] | (e.read(APB + off as u64).unwrap_or(0) & !apb_field(off).unwrap().1)
    }
    fn s(&self, off: usize, e: &Entropy) -> u32 {
        self.sens[off / 4] | e.read(SENS + off as u64).unwrap_or(0)
    }
    pub(in crate::chip::esp32s3) fn armed(&self, e: &Entropy) -> bool {
        self.readers.iter().any(Option::is_some)
            || self.temp.is_some()
            || self.scan.conversion != 0
            || self.auto(e)
            || self.irq()
    }
    pub(in crate::chip::esp32s3) fn pending_export(&self) -> bool {
        !self.scan.words.is_empty()
    }
    pub(in crate::chip::esp32s3) fn break_export(&mut self) {
        if self.apb[0x6c / 4] >> 31 != 0 {
            self.scan.broken = true;
            self.scan.frame = 0;
            self.scan.lost = self.scan.lost.saturating_add(1);
            self.scan.words.clear();
        }
    }
    pub(in crate::chip::esp32s3) fn irq(&self) -> bool {
        self.apb[0x60 / 4] & self.apb[0x5c / 4] != 0
    }
    pub(in crate::chip::esp32s3) fn peek(&self, a: u64, e: &Entropy, on: bool) -> Option<u32> {
        if RtcIo::handles(a) {
            return self.io.peek(a);
        }
        if a & 3 != 0 {
            return None;
        }
        if a >= APB {
            if !on && Entropy::legacy_mask(a) == 0 {
                return None;
            }
            let off = (a - APB) as usize;
            apb_field(off)?;
            return Some(match off {
                0x3fc => self.date,
                0x64 => self.apb[0x60 / 4] & self.apb[0x5c / 4],
                _ => self.a(off, e),
            });
        }
        let off = (a - SENS) as usize;
        sens_field(off)?;
        Some(
            self.s(off, e)
                | if off == 0x40 && self.readers[0].is_some() {
                    1 << 22
                } else {
                    0
                },
        )
    }
    pub(in crate::chip::esp32s3) fn write(
        &mut self,
        a: u64,
        v: u32,
        e: &mut Entropy,
        sar: &[u8; 16],
        env: Env,
    ) -> Result<(), Error> {
        if RtcIo::handles(a) {
            // The EXT selector and last RTC pad are on the independently gated
            // S3 IO mux. Existing awake ADC/touch pad programming shares this bank.
            if matches!(a - IO, 0xd8 | 0xdc) && self.s(0x104, e) & (1 << 31) == 0 {
                return Err("RTC IO mux clock disabled");
            }
            return self.io.write(a, v);
        }
        let old = self
            .peek(a, e, env.apb_on)
            .ok_or("unknown or gated ADC register")?;
        let digital = a >= APB;
        let off = if digital { a - APB } else { a - SENS } as usize;
        let (_, rw, ro) = if digital {
            apb_field(off)
        } else {
            sens_field(off)
        }
        .unwrap();
        let legacy = Entropy::legacy_mask(a);
        if rw | legacy == 0 || (v ^ old) & !(rw | ro | legacy) != 0 {
            return Err("read-only or reserved ADC field");
        }
        if digital && !env.apb_on && (v ^ old) & !legacy != 0 {
            return Err("digital ADC clock/reset inactive");
        }
        if digital {
            if env.apb_on {
                self.check_digital_write(off, v, old, e, env)?;
            }
        } else {
            self.sens_edges(off, v, old, e, sar, env)?
        }
        if legacy != 0 {
            let prev = e.read(a).unwrap();
            let ok = e.write(a, (prev & !legacy) | (v & legacy));
            debug_assert!(ok);
        }
        let slot = if digital {
            if off == 0x3fc {
                self.date = v;
                return Ok(());
            }
            if off == 0x68 {
                self.apb[0x60 / 4] &= !v;
                return Ok(());
            }
            &mut self.apb[off / 4]
        } else {
            &mut self.sens[off / 4]
        };
        *slot = (*slot & !rw) | (v & rw & !legacy);
        if digital {
            self.digital_edges(off, old, v, e, env);
        }
        Ok(())
    }
}

impl Adc {
    pub(in crate::chip::esp32s3) fn valid_pads(&self) -> bool {
        self.io.valid()
    }
    pub(in crate::chip::esp32s3) fn valid(
        &self,
        e: &Entropy,
        env: Env,
        digital_reset: bool,
    ) -> bool {
        if !self.io.valid()
            || !(-40000..=125000).contains(&self.mc)
            || self.mv.iter().flatten().any(|&v| v > 3300)
        {
            return false;
        }
        for (i, &v) in self.apb.iter().enumerate() {
            let off = i * 4;
            let stored = match off {
                0x60 => IRQ_MASK,
                0x40 | 0x78 => 4095,
                0x68 => 0,
                _ => apb_field(off).map_or(0, |f| f.1),
            };
            if v & !stored != 0 || v & Entropy::legacy_mask(APB + off as u64) != 0 {
                return false;
            }
        }
        for (i, &v) in self.sens.iter().enumerate() {
            let mask = sens_field(4 * i).map_or(0, |f| f.0 | f.1)
                | match i * 4 {
                    0xc => 0x10fff,
                    0x30 => 0x1cfff,
                    0x50 => 0x1ff,
                    _ => 0,
                };
            if v & !mask != 0 || v & Entropy::legacy_mask(SENS + (4 * i) as u64) != 0 {
                return false;
            }
        }
        let s = &self.scan;
        let frame_size = self.apb[0x6c / 4] as u16;
        let exporting = self.apb[0x6c / 4] >> 31 != 0;
        let reset = self.sens[0x108 / 4];
        if digital_reset
            && (*s != Scanner::default()
                || self
                    .apb
                    .iter()
                    .enumerate()
                    .any(|(i, &v)| v != apb_field(i * 4).map_or(0, |f| f.0))
                || self.date != 0x02101180)
            || reset & (1 << 30) != 0
                && (self.readers != [None; 2]
                    || s.conversion != 0
                    || self.sens[0xc / 4] & 0x1ffff != 0
                    || self.sens[0x30 / 4] & 0x1ffff != 0)
            || reset & (1 << 29) != 0 && self.sens[0x50 / 4] & 0x1ff != 0
            || self.sens[0x108 / 4] & (1 << 29) != 0 && self.temp.is_some()
            || (s.trigger != 0 || s.conversion != 0)
                && self.clocks(e, env).is_some_and(|(p, _)| p != s.period)
            || (s.broken || !exporting) && (!s.words.is_empty() || s.frame != 0)
            || !exporting && s.broken
            || exporting && frame_size == 0
            || self.sens[0x30 / 4] & 0xc000 == 0xc000
        {
            return false;
        }
        self.readers.iter().enumerate().all(|(u, p)| {
            p.is_none_or(|p| {
                (1..=25 * u64::from((self.sens[[0, 0x24][u] / 4] & 255) + 1) * 192)
                    .contains(&p.left)
                    && (p.value < 4096 || u == 1 && matches!(p.value, 0x4000 | 0x8000))
                    && self.sens[[0xc, 0x30][u] / 4] & (1 << 16) == 0
                    && self.sens[0x108 / 4] & (1 << 30) == 0
            })
        }) && self.temp.is_none_or(|p| {
            (1..=32 * 192).contains(&p.left)
                && p.value < 256
                && self.sens[0x50 / 4] & 0x1c00100 == 0x1c00000
        }) && (self.sens[0x50 / 4] & 0x100 == 0 || self.sens[0x50 / 4] & (1 << 24) != 0)
            && s.pointers
                .iter()
                .enumerate()
                .all(|(u, &v)| u32::from(v) <= self.a(0, e) >> (15 + 4 * u) & 15)
            && s.history.iter().flatten().all(|&v| v < 4096)
            && s.samples
                .iter()
                .flatten()
                .all(|v| v.value < 4096 && v.channel < 10 && s.conversion != 0)
            && s.period <= 12 * 1024 * 64 * 257
            && s.conversion <= 25 * 256 * s.period
            && s.trigger <= 8190 * s.period
            && (s.trigger == 0 || self.auto(e))
            && s.frame < (self.apb[0x6c / 4] as u16).max(1)
            && s.words.len() <= 2
            && s.words.iter().enumerate().all(|(i, w)| {
                let from_tail = (s.words.len() - 1 - i) as u32;
                w.eof
                    == (u32::from(s.frame) + u32::from(frame_size) - from_tail)
                        .is_multiple_of(u32::from(frame_size))
                    && w.byte < 4
                    && (i == 0 || w.byte == 0)
                    && w.bits & !0x3efff == 0
                    && w.bits >> 13 & 15 < 10
            })
    }
}

#[cfg(test)]
impl Adc {
    pub(in crate::chip::esp32s3) fn corrupt(&mut self, k: usize) {
        match k {
            0 => self.mv[19] = Some(3301),
            1 => self.mc = i32::MIN,
            2 => self.scan.pointers[0] = 16,
            3 => self.scan.history[1] = Some(4096),
            4 => self.scan.frame = 65535,
            5 => self.temp = Some(Conversion { left: 0, value: 1 }),
            6 => self.apb[0x60 / 4] = 1,
            7 => self.scan.trigger = u64::MAX,
            8 => self.apb[0] = 1,
            9 => self.scan.words.push_back(Word {
                bits: 0x1000,
                byte: 4,
                eof: false,
            }),
            10 => {
                self.readers[0] = Some(Conversion {
                    left: 1,
                    value: 0x4000,
                })
            }
            13 => self.scan.broken = true,
            14 => self.sens[0x30 / 4] |= 0xc000,
            15 => self.scan.frame = 1,
            19 => {
                self.sens[0x108 / 4] |= 1 << 30;
                self.sens[0xc / 4] |= 1 << 16;
            }
            _ => unreachable!(),
        }
    }
}

#[cfg(test)]
impl Adc {
    pub(in crate::chip::esp32s3) fn scan_errors(&self) -> [u32; 2] {
        [self.scan.lost, self.scan.denied]
    }
}
