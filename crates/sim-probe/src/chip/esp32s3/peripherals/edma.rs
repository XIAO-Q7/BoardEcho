//! SENSITIVE external DMA permissions apply to virtual 4 KiB regions.
#[derive(Clone, PartialEq)]
pub(in crate::chip::esp32s3) struct Edma {
    locked: bool,
    boundary: [u16; 3],
    attr_lock: [bool; 10],
    attr: [u8; 10],
}
impl Default for Edma {
    fn default() -> Self {
        Self {
            locked: false,
            boundary: [0, 0x2000, 0x2000],
            attr_lock: [false; 10],
            attr: [15; 10],
        }
    }
}
impl Edma {
    pub fn valid(&self) -> bool {
        self.attr.iter().all(|a| *a <= 15) && self.boundary.iter().all(|b| *b <= 0x3fff)
    }
    #[cfg(test)]
    pub(in crate::chip::esp32s3) fn corrupt_attr(&mut self) {
        self.attr[0] = 16;
    }
    pub fn read(&self, off: usize) -> Option<u32> {
        if off & 3 != 0 {
            return None;
        }
        Some(match off {
            0x2a8 => self.locked.into(),
            0x2ac..=0x2b4 => self.boundary[(off - 0x2ac) / 4].into(),
            0x2b8..=0x304 => {
                let j = (off - 0x2b8) / 8;
                if off & 4 == 0 {
                    self.attr_lock[j].into()
                } else {
                    self.attr[j].into()
                }
            }
            _ => return None,
        })
    }
    pub fn write(&mut self, off: usize, v: u32) -> bool {
        if self.read(off).is_none() {
            return false;
        }
        match off {
            0x2a8 => self.locked |= v & 1 != 0,
            0x2ac..=0x2b4 if !self.locked => self.boundary[(off - 0x2ac) / 4] = (v & 0x3fff) as u16,
            0x2b8..=0x304 => {
                let j = (off - 0x2b8) / 8;
                if off & 4 == 0 {
                    self.attr_lock[j] |= v & 1 != 0
                } else if !self.attr_lock[j] {
                    self.attr[j] = (v & 15) as u8
                }
            }
            _ => (),
        }
        true
    }
    pub fn permits(&self, request: u8, addr: u32, write: bool) -> bool {
        let page = ((addr - crate::chip::esp32s3::extmem::D as u32) >> 12) as u16;
        let [a, b, c] = self.boundary;
        a <= b
            && b <= c
            && (a..c).contains(&page)
            && self.attr[usize::from(request)] & (1 << (2 * u8::from(page >= b) + u8::from(write)))
                != 0
    }
}
