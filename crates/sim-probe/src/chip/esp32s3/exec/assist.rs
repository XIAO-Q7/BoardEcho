//! Functional PC recording on retired instructions. No pipeline timing or JTAG host.
//! ESP-IDF v5.5 esp32s3 system_reg.h and assist_debug_reg.h.
#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone, Copy, Default)]
struct Channel {
    enable: bool,
    recording: bool,
    pc: u32,
}

#[cfg_attr(test, derive(PartialEq))]
#[derive(Clone)]
pub(in crate::chip::esp32s3) struct Assist {
    clk: u32,
    reset: u32,
    channels: [Channel; 2],
}

pub(in crate::chip::esp32s3) const BASE: u64 = 0x600c_e000;
const CLK: u64 = 0x600c_0008;
const RESET: u64 = 0x600c_000c;
const DEBUG: u32 = 1 << 6;
const MASK: u32 = DEBUG | (1 << 7);

impl Default for Assist {
    fn default() -> Self {
        Self {
            clk: 0,
            reset: MASK,
            channels: Default::default(),
        }
    }
}
impl Assist {
    fn active(&self) -> bool {
        self.clk & !self.reset & DEBUG != 0
    }
    fn channel(addr: u64) -> Option<(usize, u64)> {
        let off = addr.checked_sub(BASE)?;
        (off < 0x120).then_some(((off / 0x90) as usize, off % 0x90))
    }
    pub(in crate::chip::esp32s3) fn read(&self, addr: u64) -> Option<u32> {
        match addr {
            CLK => return Some(self.clk),
            RESET => return Some(self.reset),
            _ => (),
        }
        let (i, off) = Self::channel(addr)?;
        let c = &self.channels[i];
        if !self.active() {
            return None;
        }
        match off {
            0x48 => Some(c.enable.into()),
            0x4c => Some(c.recording.into()),
            0x5c => Some(c.pc),
            _ => None,
        }
    }
    pub(in crate::chip::esp32s3) fn write(&mut self, addr: u64, v: u32) -> bool {
        match addr {
            CLK => {
                self.clk = v & MASK;
                return true;
            }
            RESET => {
                self.reset = v & MASK;
                if self.reset & DEBUG != 0 {
                    self.channels = Default::default();
                }
                return true;
            }
            _ => (),
        }
        let Some((i, off)) = Self::channel(addr) else {
            return false;
        };
        if !self.active() {
            return false;
        }
        match off {
            0x48 => self.channels[i].enable = v & 1 != 0,
            0x4c => self.channels[i].recording = v & 1 != 0,
            _ => return false,
        }
        true
    }
    pub(in crate::chip::esp32s3) fn retired(&mut self, core: usize, pc: u32) {
        if self.active() && self.channels[core].enable && self.channels[core].recording {
            self.channels[core].pc = pc;
        }
    }
}
