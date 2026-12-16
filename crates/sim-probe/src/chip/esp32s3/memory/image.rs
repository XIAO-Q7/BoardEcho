//! Direct-load development profile. Does not execute a mask ROM or parse flash images.
use crate::chip::esp32s3::{canonical, iram};
#[derive(Debug)]
pub(in crate::chip::esp32s3) struct Segment<'a> {
    pub addr: u32,
    pub bytes: &'a [u8],
    pub size: u32,
}
#[derive(Debug)]
pub(in crate::chip::esp32s3) struct Image<'a> {
    pub entry: u32,
    pub segments: Vec<Segment<'a>>,
}
impl<'a> Image<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self, String> {
        if data.len() < 52 || data[..7] != *b"\x7fELF\x01\x01\x01" {
            return Err("expected little-endian ELF32".into());
        }
        let u16at = |p: usize| u16::from_le_bytes(data[p..p + 2].try_into().unwrap());
        let u32at = |p: usize| u32::from_le_bytes(data[p..p + 4].try_into().unwrap());
        if (u16at(16), u16at(18), u32at(20), u16at(40), u16at(42)) != (2, 94, 1, 52, 32) {
            return Err("expected Xtensa executable with ELF32 program headers".into());
        }
        let entry = u32at(24);
        let start = u32at(28) as usize;
        let bytes = data.get(start..).ok_or("truncated phdr offset")?;
        let count = u16at(44) as usize;
        if count > bytes.len() / 32 {
            return Err("truncated phdr table".into());
        }
        let mut segments = Vec::new();
        let mut ranges = Vec::new();
        let mut executable = false;
        for i in 0..count {
            let p = start + i * 32;
            if u32at(p) != 1 {
                continue;
            }
            let offset = u32at(p + 4) as usize;
            let addr = u32at(p + 8);
            let phys = u32at(p + 12);
            let len = u32at(p + 16);
            let size = u32at(p + 20);
            let flags = u32at(p + 24);
            if len > size {
                return Err("filesz exceeds memsz".into());
            }
            if size == 0 {
                continue;
            }
            let base = canonical(addr, size).ok_or("ELF segment outside internal SRAM")?;
            if phys != 0 && canonical(phys, size) != Some(base) {
                return Err("RAM ELF has distinct load and runtime storage".into());
            }
            if flags & 1 != 0 && !iram(addr, size) {
                return Err("executable ELF segment outside IRAM".into());
            }
            let bytes = data
                .get(offset..)
                .and_then(|b| b.get(..len as usize))
                .ok_or("truncated ELF segment")?;
            if ranges.iter().any(|&(a, b)| base < b && a < base + size) {
                return Err("overlapping physical load segments".into());
            }
            ranges.push((base, base + size));
            executable |= flags & 1 != 0 && (addr..addr + len).contains(&entry);
            segments.push(Segment { addr, bytes, size });
        }
        if !executable {
            return Err("entry not in executable file data".into());
        }
        Ok(Self { entry, segments })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn image() -> Vec<u8> {
        let mut b = vec![0; 86];
        b[..7].copy_from_slice(b"\x7fELF\x01\x01\x01");
        for (p, v) in [(16, 2u16), (18, 94), (40, 52), (42, 32), (44, 1)] {
            b[p..p + 2].copy_from_slice(&v.to_le_bytes())
        }
        for (p, v) in [
            (20, 1u32),
            (24, 0x40378001),
            (28, 52),
            (52, 1),
            (56, 84),
            (60, 0x40378000),
            (68, 2),
            (72, 4),
            (76, 5),
        ] {
            b[p..p + 4].copy_from_slice(&v.to_le_bytes())
        }
        b
    }
    #[test]
    fn preserves_odd_entry_and_bss_size() {
        let b = image();
        let e = Image::parse(&b).unwrap();
        assert_eq!(e.entry, 0x40378001);
        assert_eq!(e.segments[0].bytes.len(), 2);
        assert_eq!(e.segments[0].size, 4)
    }
    #[test]
    fn rejects_bad_ram_images() {
        let mut b = image();
        for i in 0..b.len() {
            assert!(Image::parse(&b[..i]).is_err())
        }
        b[18] = 40;
        assert!(Image::parse(&b).is_err());
        for (p, v) in [
            (68, 5u32),
            (60, u32::MAX),
            (28, u32::MAX),
            (56, u32::MAX),
            (24, 0x40378003),
            (64, 0x1000),
            (60, 0x3fc88000),
        ] {
            let mut b = image();
            b[p..p + 4].copy_from_slice(&v.to_le_bytes());
            assert!(Image::parse(&b).is_err(), "field {p}")
        }
    }
}
