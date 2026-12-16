//! APB_CTRL flash access regions, in physical NOR address space. The fixed
//! board uses world 0. TRM table 15.5-2 assigns SPI1 read/write bits 6/7.
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone)]
pub(in crate::chip::esp32s3) struct Ace {
    attr: [u32; 4],
    start: [u32; 4],
    pages: [u32; 4],
    lock: bool,
}
impl Default for Ace {
    fn default() -> Self {
        Self {
            attr: [255; 4],
            start: [0, 0x10000000, 0x20000000, 0x30000000],
            pages: [4096; 4],
            lock: false,
        }
    }
}
impl Ace {
    pub(in crate::chip::esp32s3) fn allows(&self, addr: u64, bit: u32) -> bool {
        (0..4)
            .find(|&i| {
                addr >= self.start[i].into()
                    && addr < u64::from(self.start[i]) + u64::from(self.pages[i]) * 65536
            })
            .is_some_and(|i| self.attr[i] & (1 << bit) != 0)
    }
    pub(in crate::chip::esp32s3) fn ecc_enabled(&self, addr: u64) -> bool {
        self.allows(addr, 8)
    }
    pub(in crate::chip::esp32s3) fn valid(&self, allow_ecc: bool) -> bool {
        let mask = if allow_ecc { 0x1ff } else { 0xff };
        self.attr.iter().all(|v| v & !mask == 0)
            && self.start.iter().all(|v| v & 65535 == 0)
            && self.pages.iter().all(|&v| v <= 65535)
    }
    pub(in crate::chip::esp32s3) fn read(&self, off: u64) -> Option<u32> {
        Some(match off {
            0x20 => self.lock.into(),
            0x28..=0x34 => self.attr[(off as usize - 0x28) / 4],
            0x38..=0x44 => self.start[(off as usize - 0x38) / 4],
            0x48..=0x54 => self.pages[(off as usize - 0x48) / 4],
            _ => return None,
        })
    }
    pub(in crate::chip::esp32s3) fn write(&mut self, off: u64, v: u32) -> bool {
        self.write_attrs(off, v, false)
    }
    pub(in crate::chip::esp32s3) fn write_attrs(
        &mut self,
        off: u64,
        v: u32,
        allow_ecc: bool,
    ) -> bool {
        if self.read(off).is_none() {
            return false;
        }
        if self.lock {
            return true;
        }
        match off {
            0x20 => self.lock = v & 1 != 0,
            0x28..=0x34 if allow_ecc || v & 0x100 == 0 => {
                self.attr[(off as usize - 0x28) / 4] = v & 0x1ff
            }
            0x38..=0x44 if v & 65535 == 0 => self.start[(off as usize - 0x38) / 4] = v,
            0x48..=0x54 => self.pages[(off as usize - 0x48) / 4] = v & 65535,
            _ => return false,
        }
        true
    }
}
