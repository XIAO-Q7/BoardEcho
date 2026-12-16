//! SYSTEM clock/reset distribution and the awake board's modem memory power controls.
use super::clocks;
use crate::chip::esp32s3::reset::CoreLine;
pub(in crate::chip::esp32s3) const BASE: u64 = 0x600c0000;
// Known force-on latches used by rtc_sleep_pu; releasing a force-on leaves
// automatic power management in charge. The MAC/PHY is inactive on this board.
const POWER: &[(u64, u32, u32)] = &[
    (0x60026018, 0, 0x3fbf),
    (BASE + 0x14, 1, 1),
    (BASE + 0x28, 255, 4095),
    (BASE + 0x2c, 0x02001001, 0x1fffffff),
    (0x6002609c, 0x55, 0x55),
    (0x600260a8, 0x3fff, 0x3fff),
    (0x600260b0, 0x3fff, 0x3fff),
    (0x6001d054, 0xa, 0xa),
    (0x6001ccd4, 0xaa, 0xaa),
    (0x60006090, 32, 32),
    (0x600050f0, 1024, 1024),
];
pub(in crate::chip::esp32s3) const ECC_CTRL: u64 = 0x600260a0;
pub(in crate::chip::esp32s3) const ECC_MASK: u32 = 0x003c_0000;

#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone)]
pub(in crate::chip::esp32s3) struct System {
    pub(in crate::chip::esp32s3) rsa_pd: u32,
    pub(in crate::chip::esp32s3) spi_mem_ecc_ctrl: u32,
    edma_ctrl: u32,
    ctrl: u32,
    message: u32,
    power: [u32; 11],
    pub(in crate::chip::esp32s3) from_cpu: u8,
    pub(in crate::chip::esp32s3) clk: [u32; 2],
    pub(in crate::chip::esp32s3) rst: [u32; 2],
    pub(in crate::chip::esp32s3) tree: clocks::Tree,
}
impl Default for System {
    fn default() -> Self {
        Self {
            rsa_pd: 1,
            spi_mem_ecc_ctrl: 2 << 20,
            edma_ctrl: 1,
            ctrl: 4,
            message: 0,
            power: std::array::from_fn(|i| POWER[i].1),
            from_cpu: 0,
            clk: [0xf9c1e06f, 0x600],
            rst: [0, 0x1fe],
            tree: clocks::Tree::ram(),
        }
    }
}
pub(in crate::chip::esp32s3) const TWAI_GATE: u8 = 19;
pub(in crate::chip::esp32s3) const I2C_GATE: [u8; 2] = [7, 18];
pub(in crate::chip::esp32s3) const SPI_GATE: [u8; 2] = [6, 16];
impl System {
    pub(in crate::chip::esp32s3) fn usb_clocked(&self) -> bool {
        self.clk[1] & !self.rst[1] & 0x400 != 0
    }
    pub(in crate::chip::esp32s3) fn sdmmc_clocked(&self) -> bool {
        self.clk[1] & !self.rst[1] & 128 != 0
    }
    pub(in crate::chip::esp32s3) fn lcd_cam_clocked(&self) -> bool {
        self.clk[1] & !self.rst[1] & 256 != 0
    }
    pub(in crate::chip::esp32s3) fn gdma_clocked(&self) -> bool {
        self.clk[1] & !self.rst[1] & (1 << 6) != 0
    }
    pub(in crate::chip::esp32s3) fn clocked(&self, bit: u8) -> bool {
        self.clk[0] & !self.rst[0] & (1 << bit) != 0
    }

    pub(in crate::chip::esp32s3) fn lines(&self, rtc: &super::rtc_cntl::Rtc) -> [CoreLine; 2] {
        [
            CoreLine::Runnable.with_stall(rtc.stalled(0)),
            self.app().with_stall(rtc.stalled(1)),
        ]
    }
    pub(in crate::chip::esp32s3) fn app(&self) -> CoreLine {
        CoreLine::app(self.ctrl)
    }
    pub(in crate::chip::esp32s3) fn debug_release(&mut self) {
        self.ctrl = 2
    }
    pub(in crate::chip::esp32s3) fn read(&self, a: u64) -> Option<u32> {
        let off = a.wrapping_sub(BASE);
        Some(match off {
            _ if a == ECC_CTRL => self.spi_mem_ecc_ctrl,
            0x44 => self.edma_ctrl,
            0x40 => self.rsa_pd,
            0 => self.ctrl,
            4 => self.message,
            0x18 | 0x1c => self.clk[(off as usize - 0x18) / 4],
            0x20 | 0x24 => self.rst[(off as usize - 0x20) / 4],
            0x30..=0x3c => u32::from(self.from_cpu >> ((off - 0x30) / 4) & 1),
            0x10 | 0x60 => self.tree.read(off)?,
            _ => self.power[POWER.iter().position(|x| x.0 == a)?],
        })
    }
    pub(in crate::chip::esp32s3) fn write(&mut self, a: u64, v: u32) -> bool {
        let off = a.wrapping_sub(BASE);
        match off {
            _ if a == ECC_CTRL => self.spi_mem_ecc_ctrl = v & ECC_MASK,
            0x44 => self.edma_ctrl = v & 3,
            0x40 => self.rsa_pd = v & 7,
            0 => self.ctrl = v & 7,
            4 => self.message = v,
            0x18 | 0x1c => self.clk[(off as usize - 0x18) / 4] = v,
            0x20 | 0x24 => self.rst[(off as usize - 0x20) / 4] = v,
            0x30..=0x3c => {
                let bit = (off - 0x30) / 4;
                self.from_cpu = (self.from_cpu & !(1 << bit)) | ((v as u8 & 1) << bit)
            }
            0x10 | 0x60 => return self.tree.write(off, v),
            _ => {
                let Some(i) = POWER.iter().position(|x| x.0 == a) else {
                    return false;
                };
                if v & !POWER[i].2 != 0 {
                    return false;
                }
                self.power[i] = v
            }
        }
        true
    }
}
