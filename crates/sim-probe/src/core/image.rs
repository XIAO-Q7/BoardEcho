//! Flash-resident bare-metal images. Read the ELF program headers, not section names.
//! The guest startup routine initializes RAM from its Flash load image.
use super::{contains, CoreError, MemoryLayout};
use std::borrow::Cow;
use CoreError::InvalidImage;

/// Public read-only view of a parsed ELF32, Intel HEX, or raw BIN Cortex-M Flash image.
#[derive(Clone, Debug)]
pub struct BootImageView<'a> {
    pub big: bool,
    pub sp: u32,
    pub reset: u32,
    pub segments: Vec<(u64, Cow<'a, [u8]>)>,
    pub exec_ranges: Vec<(u64, u64)>,
}

impl<'a> BootImageView<'a> {
    pub fn parse(
        data: &'a [u8],
        m: MemoryLayout,
        extra_ram: Option<(u64, u64)>,
    ) -> Result<Self, CoreError> {
        Self::parse_at(data, m, extra_ram, Default::default())
    }
    pub fn parse_at(
        data: &'a [u8],
        m: MemoryLayout,
        extra_ram: Option<(u64, u64)>,
        placement: ImagePlacement,
    ) -> Result<Self, CoreError> {
        let bank = extra_ram.map(|(base, size)| super::RamBank {
            base,
            size,
            dma: false,
        });
        let parsed = BootImage::parse(data, m, bank, placement)?;
        Ok(Self {
            big: parsed.big,
            sp: parsed.sp,
            reset: parsed.reset,
            segments: parsed.segments,
            exec_ranges: parsed.exec_ranges,
        })
    }

    pub fn read_bytes(&self, addr: u64, out: &mut [u8]) -> bool {
        if out.is_empty() {
            return true;
        }
        for (base, bytes) in &self.segments {
            let base = *base;
            if addr >= base {
                let Ok(off) = usize::try_from(addr - base) else {
                    continue;
                };
                if off.checked_add(out.len()).is_some_and(|e| e <= bytes.len()) {
                    out.copy_from_slice(&bytes[off..off + out.len()]);
                    return true;
                }
            }
        }
        false
    }

    pub fn slice(&self, addr: u64, len: usize) -> Option<&[u8]> {
        for (base, bytes) in &self.segments {
            let base = *base;
            if addr >= base {
                let Ok(off) = usize::try_from(addr - base) else {
                    continue;
                };
                if off.checked_add(len).is_some_and(|e| e <= bytes.len()) {
                    return Some(&bytes[off..off + len]);
                }
            }
        }
        None
    }

    pub fn read_u16(&self, addr: u64) -> Option<u16> {
        let mut b = [0u8; 2];
        if !self.read_bytes(addr, &mut b) {
            return None;
        }
        // Thumb instruction fetch is always little-endian; data endianness follows `self.big`.
        Some(if self.big {
            u16::from_be_bytes(b)
        } else {
            u16::from_le_bytes(b)
        })
    }

    pub fn read_u32(&self, addr: u64) -> Option<u32> {
        let mut b = [0u8; 4];
        if !self.read_bytes(addr, &mut b) {
            return None;
        }
        Some(if self.big {
            u32::from_be_bytes(b)
        } else {
            u32::from_le_bytes(b)
        })
    }

    pub fn is_exec(&self, addr: u64) -> bool {
        let a = addr & !1;
        self.exec_ranges
            .iter()
            .any(|&(base, len)| a >= base && a < base + len)
    }

    /// End address (exclusive) of the highest loaded Flash segment.
    pub fn image_end(&self) -> u64 {
        self.segments
            .iter()
            .map(|(base, bytes)| base + bytes.len() as u64)
            .max()
            .unwrap_or(0)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ImagePlacement {
    pub load_addr: Option<u64>,
    pub boot_vtor: Option<u64>,
}

pub(super) struct BootImage<'a> {
    pub big: bool,
    pub sp: u32,
    pub reset: u32,
    pub segments: Vec<(u64, Cow<'a, [u8]>)>,
    pub exec_ranges: Vec<(u64, u64)>,
}

impl<'a> BootImage<'a> {
    pub fn parse(
        data: &'a [u8],
        m: MemoryLayout,
        bank: Option<super::RamBank>,
        placement: ImagePlacement,
    ) -> Result<Self, CoreError> {
        let base = placement.load_addr.unwrap_or(m.flash_base);
        let vtor = placement.boot_vtor.unwrap_or(base);
        if (placement.load_addr.is_some() || placement.boot_vtor.is_some()) && vtor & 127 != 0 {
            return Err(InvalidImage("boot VTOR must be 128-byte aligned"));
        }
        let mut segments = Vec::new();
        let mut exec = Vec::new();
        let mut big = false;
        if data.starts_with(b"\x7fELF") {
            if placement.load_addr.is_some() || placement.boot_vtor.is_some() {
                return Err(InvalidImage("image placement applies only to raw BIN"));
            }
            if data.len() < 52 || data[4] != 1 || !matches!(data[5], 1 | 2) || data[6] != 1 {
                return Err(InvalidImage("expected ELF32"));
            }
            big = data[5] == 2;
            let u16at = |i: usize| {
                let a = data[i..i + 2].try_into().unwrap();
                if big {
                    u16::from_be_bytes(a)
                } else {
                    u16::from_le_bytes(a)
                }
            };
            let u32at = |i: usize| {
                let a = data[i..i + 4].try_into().unwrap();
                if big {
                    u32::from_be_bytes(a)
                } else {
                    u32::from_le_bytes(a)
                }
            };
            if u16at(16) != 2
                || u16at(18) != 40
                || u32at(20) != 1
                || u16at(40) != 52
                || u16at(42) != 32
                || (u32at(36) & 0x00800000 != 0) != big
            {
                return Err(InvalidImage("expected ARM executable in LE or BE8 format"));
            }
            let off = u32at(28) as usize;
            let count = usize::from(u16at(44));
            if off.checked_add(count * 32).is_none_or(|e| e > data.len()) {
                return Err(InvalidImage("truncated program headers"));
            }
            for i in 0..count {
                let h = off + 32 * i;
                if u32at(h) != 1 {
                    continue;
                }
                let len = u32at(h + 16) as usize;
                if len > u32at(h + 20) as usize {
                    return Err(InvalidImage("ELF filesz exceeds memsz"));
                }
                if len == 0 {
                    continue;
                }
                let start = u32at(h + 4) as usize;
                let bytes = start
                    .checked_add(len)
                    .and_then(|e| data.get(start..e))
                    .ok_or(InvalidImage("truncated load segment"))?;
                let addr = u64::from(u32at(h + 12));
                if !contains(m.flash_base, m.flash_size, addr, len as u64) {
                    return Err(InvalidImage("load segment outside Flash"));
                }
                segments.push((addr, Cow::Borrowed(bytes)));
                if u32at(h + 24) & 1 != 0 {
                    exec.push((addr, len as u64));
                }
            }
            segments.sort_unstable_by_key(|s| s.0);
            if segments
                .windows(2)
                .any(|p| p[0].0 + p[0].1.len() as u64 > p[1].0)
            {
                return Err(InvalidImage("overlapping load segments"));
            }
        } else if data.starts_with(b":") {
            if placement.load_addr.is_some() {
                return Err(InvalidImage("HEX specifies its own load addresses"));
            }
            for (addr, bytes) in super::ihex::segments(data)? {
                let len = bytes.len() as u64;
                if !contains(m.flash_base, m.flash_size, addr, len) {
                    return Err(InvalidImage("HEX segment outside Flash"));
                }
                exec.push((addr, len));
                segments.push((addr, Cow::Owned(bytes)));
            }
        } else {
            let len = data.len() as u64;
            if !contains(m.flash_base, m.flash_size, base, len)
                && !contains(m.ram_base, m.ram_size, base, len)
                && !bank.is_some_and(|b| contains(b.base, b.size, base, len))
            {
                return Err(InvalidImage("raw image outside Flash or SRAM"));
            }
            segments.push((base, Cow::Borrowed(data)));
            exec.push((base, len));
        }
        let vectors = segments
            .iter()
            .find_map(|(base, bytes)| {
                let offset = usize::try_from(vtor.checked_sub(*base)?).ok()?;
                bytes.get(offset..)?.get(..8)
            })
            .ok_or(InvalidImage("vector table missing"))?;
        let word = |i: usize| {
            let a = vectors[i..i + 4].try_into().unwrap();
            if big {
                u32::from_be_bytes(a)
            } else {
                u32::from_le_bytes(a)
            }
        };
        let sp = word(0) & !3;
        let reset = word(4);
        let stack_in = |base, size| {
            u64::from(sp)
                .checked_sub(4)
                .is_some_and(|a| contains(base, size, a, 4))
        };
        if !stack_in(m.ram_base, m.ram_size) && !bank.is_some_and(|b| stack_in(b.base, b.size)) {
            return Err(InvalidImage("initial MSP outside SRAM"));
        }
        if reset & 1 == 0
            || !exec
                .iter()
                .any(|&(base, len)| contains(base, len, u64::from(reset & !1), 2))
        {
            return Err(InvalidImage("reset handler outside executable image"));
        }
        Ok(Self {
            big,
            sp,
            reset,
            segments,
            exec_ranges: exec,
        })
    }
}
